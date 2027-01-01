//! The fields of the composer that turn a delegated review into an automated
//! one: a checkbox, and under it, once checked, what an automated review does,
//! the rounds it runs at most, and whether the assistant may escalate a comment
//! to the reviewer.
//!
//! The composer draws them over the message to the delegate, for a draft of
//! [`Kind::Delegate`] on a server that runs automated reviews, and the draft
//! holds what they say ([`crate::composer::Settings`]).
//! While proposals wait for the reviewer's answer the checkbox is disabled and
//! says why: an automated review can't start then, and a delegated review can.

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
    composer::{Draft, Kind, Settings},
    text, widget,
};

/// What an automated review does that a delegated review doesn't, under the
/// checkbox that starts one.
const EXPLAINED: &str = "Refers each proposal to the assistant unread, with edits allowed, and \
                         reviews again, until nothing is proposed.";

/// The fields that turn the draft of `kind` into one that starts an automated
/// review; nothing for a draft that can't start one.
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
    // Proposals that come to wait while the box is checked uncheck it: what
    // the button starts is what the box says.
    Effect::new(move |_| {
        if compose.proposals.get() > 0 && automated.get() {
            set(compose, |settings| settings.automated = false);
        }
    });

    Some((toggle(compose, automated), move || {
        automated
            .get()
            .then(|| (rounds(compose), escalate(compose)))
    }))
}

/// Change the settings of the automated review the open draft can start.
fn set(compose: Compose, change: impl FnOnce(&mut Settings)) {
    compose.draft.update(|draft| {
        if let Some(settings) = draft.as_mut().and_then(|draft| draft.automation.as_mut()) {
            change(settings);
        }
    });
}

/// The checkbox that makes the draft start an automated review, checked while
/// `automated` says it does, over what that means once it is; or, while
/// proposals wait, disabled over why.
///
/// Unchecked, it is one row: on a phone the composer opens with the keyboard
/// up, and a taller one would push its button out of view.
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
                    set(compose, |settings| settings.automated = checked);
                }),
            span().child("Automated review"),
        )),
        move || {
            let note = match compose.proposals.get() {
                0 if automated.get() => Some(EXPLAINED.to_owned()),
                0 => None,
                waiting => Some(text::automation_blocked(waiting)),
            };

            note.map(|note| p().class(widget::NOTE).child(note))
        },
    ))
}

/// The number of rounds the automated review runs at most.
///
/// A field that holds no number reads as no rounds, which the draft refuses to
/// start with.
fn rounds(compose: Compose) -> impl RenderHtml {
    label().class(widget::FIELD).child((
        span().child("Rounds at most"),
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
                set(compose, |settings| settings.max_rounds = rounds);
            }),
    ))
}

/// Whether the assistant may escalate a comment to the reviewer, which ends the
/// automated review.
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
                set(compose, |settings| settings.escalate = checked);
            }),
        span().child("Let the assistant escalate to me"),
    ))
}
