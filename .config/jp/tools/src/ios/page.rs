//! `ios_run` and `ios_touch`: the page in Safari, read with JavaScript and
//! touched through iOS.
//!
//! A touch is a tap or a long press at a screen point, which iOS hit-tests and
//! turns into the events a finger would cause.
//! The point is the middle of the first line box of the element, moved from the
//! viewport to the screen by an offset Appium measures once and again whenever
//! Safari's viewports change: its bars collapse, or the on-screen keyboard
//! shrinks or pans the visual viewport.

use camino::Utf8Path;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Calibration, Viewport, appium::Appium, save, started};
use crate::util::{ToolResult, error};

/// What a page shows that a touch can change, as a script reads it.
///
/// Defined once and shared by the scripts that read the page before and after.
const STATE: &str = r#"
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

/// Find the element `arguments[0]` selects, scroll it to the middle of the
/// viewport, and answer the middle of its first line box, whether anything
/// covers that point, and the page as it is before the touch.
const LOCATE: &str = r"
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

/// Insert `arguments[0]` where the caret is in the field that has focus, as the
/// keyboard's own insertion does, firing `beforeinput` and `input`, when that
/// field is the element `arguments[1]` selects or is in it; answer `true`, or
/// else what has focus instead, `null` for nothing.
///
/// The touch before it focused the field and raised the on-screen keyboard, as
/// a finger does.
/// A field focused earlier keeps the focus when the touch missed, and the text
/// would go there.
/// The text itself goes in at once, not a key at a time: `XCTest` presses each
/// key for most of a second.
const INSERT: &str = r"
const field = document.activeElement;
if (!field || field === document.body) return null;
const target = document.querySelectorAll(arguments[1])[0];
if (!target || !(field === target || target.contains(field))) return describe(field);
return document.execCommand('insertText', false, arguments[0]) || null;
";

/// The page a moment after the touch, once what it caused has drawn.
const AFTER: &str = r"
await new Promise(done => setTimeout(done, 300));
return state();
";

/// What `ios_touch` was asked to do.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Touch {
    pub selector: String,
    /// A long press, to select text or open a menu, rather than a tap.
    pub long: bool,
    /// How long a long press holds, in seconds.
    pub duration: f64,
    /// What to type into the element once it is touched.
    pub text: Option<String>,
}

/// What a page shows that a touch can change.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub(crate) struct State {
    pub url: String,
    pub focus: Option<String>,
    pub selection: String,
    pub shown: Vec<String>,
}

/// Where the element to touch is.
#[derive(Debug, Deserialize)]
struct Located {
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
    before: State,
}

/// `script`, a function body that may `await` and `return`, as one Appium runs.
pub(crate) fn wrap(script: &str) -> String {
    format!("return (async () => {{\n{script}\n}})();")
}

/// What changed between `before` and `after`, one sentence each.
pub(crate) fn changes(before: &State, after: &State) -> Vec<String> {
    let mut out = Vec::new();
    if before.url != after.url {
        out.push(format!("Went to {}.", after.url));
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
            None => "Nothing has focus.".to_owned(),
        });
    }
    if before.selection != after.selection {
        out.push(if after.selection.is_empty() {
            "The selection cleared.".to_owned()
        } else {
            format!("Selected \"{}\".", after.selection)
        });
    }
    if out.is_empty() {
        out.push("Nothing that shows changed.".to_owned());
    }

    out
}

pub(crate) async fn run<A: Appium>(dir: &Utf8Path, appium: &A, script: &str) -> ToolResult {
    let (_, session) = started(dir)?;
    let value = appium.execute(&session, &wrap(script), json!([])).await?;

    Ok(match value {
        Value::String(text) => text,
        Value::Null => "The script returned nothing.".to_owned(),
        other => serde_json::to_string_pretty(&other).unwrap_or_default(),
    }
    .into())
}

pub(crate) async fn touch<A: Appium>(dir: &Utf8Path, appium: &A, touch: &Touch) -> ToolResult {
    let (mut record, session) = started(dir)?;

    let located = appium
        .execute(
            &session,
            &wrap(&format!("{STATE}{LOCATE}")),
            json!([touch.selector]),
        )
        .await?;
    let located: Located = serde_json::from_value(located)
        .map_err(|e| format!("The page answered something unexpected for the element: {e}"))?;
    if located.count == 0 {
        return error(format!("Nothing on the page matches `{}`.", touch.selector));
    }
    if let Some(cover) = &located.cover {
        return error(format!(
            "{} is covered by {cover}, which a touch there would reach instead.",
            located.element
        ));
    }

    let calibration = match record.calibration {
        Some(calibration) if calibration.viewport.same(&located.viewport) => calibration,
        _ => {
            let measured = appium
                .mobile(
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
            save(dir, &record)?;
            calibration
        }
    };

    let (x, y) = calibration.screen(located.x, located.y);
    let verb = if touch.long {
        appium
            .mobile(
                &session,
                "touchAndHold",
                json!({ "x": x, "y": y, "duration": touch.duration }),
            )
            .await?;
        "Long-pressed"
    } else {
        appium
            .mobile(&session, "tap", json!({ "x": x, "y": y }))
            .await?;
        "Tapped"
    };
    if let Some(text) = &touch.text
        && let Err(why) = enter(appium, &session, &touch.selector, text).await?
    {
        return error(format!("{verb} {}, but {why}", located.element));
    }

    let after = appium
        .execute(&session, &wrap(&format!("{STATE}{AFTER}")), json!([]))
        .await?;
    let after: State = serde_json::from_value(after)
        .map_err(|e| format!("The page answered something unexpected after the touch: {e}"))?;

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
    for line in changes(&located.before, &after) {
        out.push_str(&line);
        out.push('\n');
    }

    Ok(out.into())
}

/// Enter `text` into the field that has focus, when that is the element
/// `selector` selects or is in it; else say why not, as the end of a sentence.
async fn enter<A: Appium>(
    appium: &A,
    session: &str,
    selector: &str,
    text: &str,
) -> Result<Result<(), String>, String> {
    let inserted = appium
        .execute(
            session,
            &wrap(&format!("{STATE}{INSERT}")),
            json!([text, selector]),
        )
        .await?;

    Ok(match inserted {
        Value::Bool(true) => Ok(()),
        Value::String(focus) => Err(format!(
            "focus is on {focus}, not on it: the text wasn't entered."
        )),
        _ => Err("nothing that takes text had focus after it.".to_owned()),
    })
}

#[cfg(test)]
#[path = "page_tests.rs"]
mod tests;
