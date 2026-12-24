//! `ios_run` and `ios_touch` implementations for interacting with Safari pages.
//!
//! Each touch dispatches a native tap or long press at a screen coordinate,
//! which iOS hit-tests like finger input.
//! Coordinates target the center of the element's first line box, mapped from
//! viewport to screen space using a calibration that Appium recalculates
//! whenever Safari's viewport dimensions or visual viewport offset change.

use camino::Utf8Path;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Calibration, Viewport, appium::Appium, load_active_session, save_record};
use crate::util::{ToolResult, error};

/// Shared JavaScript helper capturing visible landmarks, active focus,
/// selection, and URL before and after a touch.
const STATE_SCRIPT: &str = r#"
const name = e => (e.getAttribute('aria-label') || e.textContent || '').trim().replace(/\s+/g, ' ').slice(0, 60);
const visible = e => {
  const r = e.getBoundingClientRect();
  const s = getComputedStyle(e);
  return r.width > 0 && r.height > 0 && s.visibility !== 'hidden' && s.display !== 'none';
};
const describe = e => `${e.getAttribute('role') || e.tagName.toLowerCase()} "${name(e)}"`;
const state = () => {
  const shown = [...document.querySelectorAll(
    '[role=dialog],[role=region],[role=group],[role=toolbar],[role=alert],aside[aria-label],[aria-expanded="true"],[aria-pressed="true"],[aria-current]:not([aria-current="false"])'
  )].filter(visible).map(describe);
  const active = document.activeElement;
  return {
    url: location.href,
    focus: active && active !== document.body ? describe(active) : null,
    selection: String(getSelection()).slice(0, 80),
    shown,
  };
};
"#;

/// Locates the first element matching `arguments[0]`, scrolls it to the center
/// of the viewport, and returns its first line-box center, any covering
/// element, viewport metrics, and pre-touch page state.
const LOCATE_SCRIPT: &str = r"
const all = document.querySelectorAll(arguments[0]);
const element = all[0];
if (!element) return { count: 0 };
element.scrollIntoView({ block: 'center', inline: 'nearest', behavior: 'instant' });
await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
const boxes = [...element.getClientRects()].filter(r => r.width > 0 && r.height > 0);
const box = boxes[0] ?? element.getBoundingClientRect();
const x = box.left + box.width / 2;
const y = box.top + box.height / 2;
const hit = document.elementFromPoint(x, y);
const before = state();
const vv = visualViewport;
return {
  count: all.length,
  x,
  y,
  viewport: {
    inner_width: innerWidth,
    inner_height: innerHeight,
    width: vv?.width ?? innerWidth,
    height: vv?.height ?? innerHeight,
    left: vv?.offsetLeft ?? 0,
    top: vv?.offsetTop ?? 0,
    scale: vv?.scale ?? 1,
  },
  element: describe(element),
  cover: hit && (hit === element || element.contains(hit)) ? null : (hit ? describe(hit.closest('[role],[aria-label],aside,header,dialog') ?? hit) : 'nothing'),
  before,
};
";

/// Inserts `arguments[0]` into the focused element using `execCommand`,
/// verifying that focus belongs to `arguments[1]` or a descendant.
///
/// Returns `true` on success, a description of the unexpectedly focused element
/// if focus landed elsewhere, or `null` if nothing is focused.
/// Using `execCommand('insertText')` fires `beforeinput` and `input`
/// immediately, avoiding `XCTest`'s slow per-keystroke typing.
const INSERT_SCRIPT: &str = r"
const field = document.activeElement;
if (!field || field === document.body) return null;
const target = document.querySelectorAll(arguments[1])[0];
if (!target || !(field === target || target.contains(field))) return describe(field);
return document.execCommand('insertText', false, arguments[0]) || null;
";

/// Waits 300ms for post-touch rendering and returns the updated page state.
const AFTER_SCRIPT: &str = r"
await new Promise(done => setTimeout(done, 300));
return state();
";

/// Parameters for an `ios_touch` action.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Touch {
    pub selector: String,
    /// Perform a long press instead of a tap.
    pub long_press: bool,
    /// Hold duration for a long press, in seconds.
    pub duration: f64,
    /// Optional text to insert after the touch focuses the element.
    pub text: Option<String>,
}

/// Snapshot of page state used to report what a touch changed.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub(crate) struct PageState {
    pub url: String,
    pub focus: Option<String>,
    pub selection: String,
    pub shown: Vec<String>,
}

/// Element geometry and pre-touch state returned by [`LOCATE_SCRIPT`].
#[derive(Debug, Deserialize)]
struct LocatedElement {
    count: usize,
    #[serde(default)]
    x: f64,
    #[serde(default)]
    y: f64,
    #[serde(default)]
    viewport: Viewport,
    #[serde(default)]
    element: String,
    cover: Option<String>,
    #[serde(default)]
    before: PageState,
}

/// Wraps an async function body so Appium's `execute/sync` awaits its result.
pub(crate) fn wrap_async_script(script: &str) -> String {
    format!("return (async () => {{\n{script}\n}})();")
}

/// Summarizes state differences between `before` and `after` as sentences.
pub(crate) fn describe_changes(before: &PageState, after: &PageState) -> Vec<String> {
    let mut out = Vec::new();
    if before.url != after.url {
        out.push(format!("Navigated to {}.", after.url));
    }
    let opened: Vec<&str> = after
        .shown
        .iter()
        .filter(|shown| !before.shown.contains(shown))
        .map(String::as_str)
        .collect();
    if !opened.is_empty() {
        out.push(format!("Opened {}.", opened.join(", ")));
    }
    let closed: Vec<&str> = before
        .shown
        .iter()
        .filter(|shown| !after.shown.contains(shown))
        .map(String::as_str)
        .collect();
    if !closed.is_empty() {
        out.push(format!("Closed {}.", closed.join(", ")));
    }
    if before.focus != after.focus {
        out.push(match &after.focus {
            Some(focus) => format!("Focus moved to {focus}."),
            None => "Focus cleared.".to_owned(),
        });
    }
    if before.selection != after.selection {
        out.push(if after.selection.is_empty() {
            "Selection cleared.".to_owned()
        } else {
            format!("Selected \"{}\".", after.selection)
        });
    }
    if out.is_empty() {
        out.push("No visible page state changed.".to_owned());
    }

    out
}

pub(crate) async fn run<A: Appium>(dir: &Utf8Path, appium: &A, script: &str) -> ToolResult {
    let (_, session) = load_active_session(dir)?;
    let value = appium
        .execute(&session, &wrap_async_script(script), json!([]))
        .await?;

    Ok(match value {
        Value::String(text) => text,
        Value::Null => "The script returned no value.".to_owned(),
        other => serde_json::to_string_pretty(&other).unwrap_or_default(),
    }
    .into())
}

pub(crate) async fn touch<A: Appium>(dir: &Utf8Path, appium: &A, touch: &Touch) -> ToolResult {
    let (mut record, session) = load_active_session(dir)?;

    let located = appium
        .execute(
            &session,
            &wrap_async_script(&format!("{STATE_SCRIPT}{LOCATE_SCRIPT}")),
            json!([touch.selector]),
        )
        .await?;
    let located: LocatedElement = serde_json::from_value(located)
        .map_err(|e| format!("Unexpected element payload from Safari: {e}"))?;
    if located.count == 0 {
        return error(format!(
            "No element on the page matches `{}`.",
            touch.selector
        ));
    }
    if let Some(cover) = &located.cover {
        return error(format!(
            "{} is covered by {cover}, which would intercept the touch.",
            located.element
        ));
    }

    let calibration = match record.calibration {
        Some(calibration) if calibration.viewport.matches(&located.viewport) => calibration,
        _ => {
            let measured = appium
                .execute_mobile(
                    &session,
                    "calibrateWebToRealCoordinatesTranslation",
                    json!({}),
                )
                .await?;
            let calibration = Calibration {
                offset_x: measured["offsetX"].as_f64().unwrap_or(0.0),
                offset_y: measured["offsetY"].as_f64().unwrap_or(0.0),
                ratio_x: measured["pixelRatioX"].as_f64().unwrap_or(1.0),
                ratio_y: measured["pixelRatioY"].as_f64().unwrap_or(1.0),
                viewport: located.viewport,
            };
            record.calibration = Some(calibration);
            save_record(dir, &record)?;
            calibration
        }
    };

    let (x, y) = calibration.map_to_screen(located.x, located.y);
    let verb = if touch.long_press {
        appium
            .execute_mobile(
                &session,
                "touchAndHold",
                json!({ "x": x, "y": y, "duration": touch.duration }),
            )
            .await?;
        "Long-pressed"
    } else {
        appium
            .execute_mobile(&session, "tap", json!({ "x": x, "y": y }))
            .await?;
        "Tapped"
    };
    if let Some(text) = &touch.text
        && let Err(why) = insert_text(appium, &session, &touch.selector, text).await?
    {
        return error(format!("{verb} {}, but {why}", located.element));
    }

    let after = appium
        .execute(
            &session,
            &wrap_async_script(&format!("{STATE_SCRIPT}{AFTER_SCRIPT}")),
            json!([]),
        )
        .await?;
    let after: PageState = serde_json::from_value(after)
        .map_err(|e| format!("Unexpected page state payload from Safari after touch: {e}"))?;

    let mut out = format!("{verb} {} at ({x:.0}, {y:.0}) on screen", located.element);
    if let Some(text) = &touch.text {
        out.push_str(&format!(
            ", and entered {} characters",
            text.chars().count()
        ));
    }
    if located.count > 1 {
        out.push_str(&format!(", the first of {} matches", located.count));
    }
    out.push_str(".\n");
    for line in describe_changes(&located.before, &after) {
        out.push_str(&line);
        out.push('\n');
    }

    Ok(out.into())
}

/// Inserts `text` into the focused element if it matches or lies inside
/// `selector`.
async fn insert_text<A: Appium>(
    appium: &A,
    session: &str,
    selector: &str,
    text: &str,
) -> Result<Result<(), String>, String> {
    let inserted = appium
        .execute(
            session,
            &wrap_async_script(&format!("{STATE_SCRIPT}{INSERT_SCRIPT}")),
            json!([text, selector]),
        )
        .await?;

    Ok(match inserted {
        Value::Bool(true) => Ok(()),
        Value::String(focus) => Err(format!(
            "focus is on {focus} instead of the target element, so text was not entered."
        )),
        _ => Err("no editable element received focus, so text was not entered.".to_owned()),
    })
}

#[cfg(test)]
#[path = "page_tests.rs"]
mod tests;
