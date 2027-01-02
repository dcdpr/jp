//! Automated review controls rendered inside the delegated review composer: an
//! **Automated review** toggle, a short explanation, a maximum rounds input,
//! and an escalation toggle.
//!
//! Shown above the delegate instructions field for [`Kind::Delegate`] drafts
//! when the server supports automated reviews.
//! Draft settings are stored in [`crate::composer::AutomationSettings`].
//! While proposals await the reviewer's answer, the toggle is disabled with a
//! note explaining why.

use leptos_dom::helpers::{event_target_checked, event_target_value};
use reactive_graph::{computed::Memo, effect::Effect, prelude::*};
use tachys::{
    html::{
        element::{div, input, label, p, span},
        event as ev,
    },
    prelude::*,
};
use web_sys::KeyboardEvent;

use crate::{
    compose::{Compose, save_on_enter},
    composer::{AutomationSettings, Draft, Kind},
    text, widget,
};

/// Help text shown under the **Automated review** checkbox when enabled.
const AUTOMATION_DESCRIPTION: &str = "Refers each proposal to the assistant unread with edits \
                                      allowed, repeating until no new proposals are made.";

/// Render automated review controls for a [`Kind::Delegate`] draft when the
/// server supports automated reviews; returns `None` otherwise.
pub(crate) fn settings(compose: Compose, kind: &Kind) -> Option<impl RenderHtml + use<>> {
    let offered = compose.draft.with_untracked(|draft| {
        draft
            .as_ref()
            .is_some_and(|draft| draft.automation.is_some())
    });
    if !matches!(kind, Kind::Delegate { .. }) || !offered {
        return None;
    }

    let automated = Memo::new(move |_| {
        compose
            .draft
            .with(|draft| draft.as_ref().is_some_and(Draft::automated))
    });
    // Uncheck the toggle if proposals arrive while it is checked so the submit
    // button always matches the checkbox state.
    Effect::new(move |_| {
        if compose.proposals.get() > 0 && automated.get() {
            update_settings(compose, |settings| settings.automated = false);
        }
    });

    Some((toggle(compose, automated), move || {
        automated
            .get()
            .then(|| (rounds(compose), escalate(compose)))
    }))
}

/// Apply `change` to the active draft's automated review settings.
fn update_settings(compose: Compose, change: impl FnOnce(&mut AutomationSettings)) {
    compose.draft.update(|draft| {
        if let Some(settings) = draft.as_mut().and_then(|draft| draft.automation.as_mut()) {
            change(settings);
        }
    });
}

/// Render the **Automated review** checkbox and its status or explanation note.
///
/// Kept to a single row while unchecked so the submit button stays visible on
/// mobile viewports when the on-screen keyboard is open.
fn toggle(compose: Compose, automated: Memo<bool>) -> impl RenderHtml {
    let blocked = move || compose.proposals.get() > 0;

    div().class("grid gap-1").child((
        label().class(widget::CHECK).child((
            input()
                .attr("type", "checkbox")
                .prop("checked", move || automated.get())
                .prop("disabled", move || compose.saving.get() || blocked())
                .on(ev::change, move |event| {
                    let checked = event_target_checked(&event);
                    update_settings(compose, |settings| settings.automated = checked);
                }),
            span().child("Automated review"),
        )),
        move || {
            let note = match compose.proposals.get() {
                0 if automated.get() => Some(AUTOMATION_DESCRIPTION.to_owned()),
                0 => None,
                waiting => Some(text::automation_blocked(waiting)),
            };

            note.map(|note| p().class(widget::NOTE).child(note))
        },
    ))
}

/// Render the maximum rounds numeric input.
///
/// An empty or unparseable input stores `0`, which fails draft validation.
fn rounds(compose: Compose) -> impl RenderHtml {
    label().class(widget::FIELD).child((
        span().child("Maximum rounds"),
        input()
            .class(widget::INPUT)
            .attr("type", "number")
            .attr("min", "1")
            .attr("inputmode", "numeric")
            .prop("value", move || {
                compose.draft.with(|draft| {
                    draft
                        .as_ref()
                        .and_then(|draft| draft.automation.as_ref())
                        .map(|settings| settings.max_rounds)
                        .filter(|rounds| *rounds > 0)
                        .map_or_else(String::new, |rounds| rounds.to_string())
                })
            })
            .prop("disabled", move || compose.saving.get())
            .on(ev::keydown, move |event: KeyboardEvent| {
                save_on_enter(compose, &event);
            })
            .on(ev::input, move |event| {
                let rounds = event_target_value(&event).trim().parse().unwrap_or(0);
                update_settings(compose, |settings| settings.max_rounds = rounds);
            }),
    ))
}

/// Render the checkbox controlling whether the assistant may escalate comments
/// to the reviewer.
fn escalate(compose: Compose) -> impl RenderHtml {
    label().class(widget::CHECK).child((
        input()
            .attr("type", "checkbox")
            .prop("checked", move || {
                compose.draft.with(|draft| {
                    draft
                        .as_ref()
                        .and_then(|draft| draft.automation.as_ref())
                        .is_some_and(|settings| settings.escalate)
                })
            })
            .prop("disabled", move || compose.saving.get())
            .on(ev::change, move |event| {
                let checked = event_target_checked(&event);
                update_settings(compose, |settings| settings.escalate = checked);
            }),
        span().child("Allow the assistant to escalate to me"),
    ))
}
