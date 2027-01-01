//! Top-bar action controls: starting a delegated review, sending a pass,
//! stopping an active run owned by this server, and reopening a closed review.

use std::iter;

use jp_review_api::{Profile, RunKind, Running, StopRequest};
use reactive_graph::prelude::*;
use tachys::{
    html::element::{button, span},
    prelude::*,
};

use super::{Page, write};
use crate::{
    actions,
    client::{self, Call},
    composer::Draft,
    text,
    widget::{self, Tone},
};

/// Render the top-bar action controls: delegate and send buttons when idle, a
/// stop button when this server owns an active run, or a reopen button when
/// closed.
///
/// Disables the delegate and send controls with an explanatory tooltip when the
/// review belongs to a different checkout from the server's checkout.
pub(super) fn top_bar(page: Page) -> impl RenderHtml {
    move || {
        if !write::writable(page) {
            return write::closed(page).then(|| {
                widget::action(Tone::Plain, "Reopen", move || {
                    let id = page.compose().id.get_value();
                    write::write(page, Call::post_empty(client::reopen_url(&id)));
                })
                .into_any()
            });
        }
        let running = page
            .status
            .with(|status| status.as_ref().and_then(|status| status.running.clone()));

        Some(match running {
            None => match unavailable_reason(page) {
                Some(why) => disabled_controls(page, &why),
                None => (delegate(page), send(page)).into_any(),
            },
            Some(running) if running.stoppable => widget::action(Tone::Plain, "Stop", move || {
                stop(page, &running);
            })
            .into_any(),
            Some(_) => ().into_any(),
        })
    }
}

/// Return the tooltip explaining why this server cannot run passes or delegated
/// reviews for the review, or `None` when runs are allowed here.
fn unavailable_reason(page: Page) -> Option<String> {
    let checkout = page
        .status
        .with(|status| status.as_ref()?.checkout.clone())?;

    text::run_unavailable_reason(&checkout, &page.compose().id.get_value())
}

/// Render disabled delegate (when profiles exist) and send buttons with
/// `reason` as their tooltip.
fn disabled_controls(page: Page, reason: &str) -> AnyView {
    let profiled = page.status.with(|status| {
        status
            .as_ref()
            .is_some_and(|status| !status.profiles.is_empty())
    });
    let pending = page.review.with(|review| {
        review
            .as_ref()
            .map_or(0, |review| actions::pending(&review.comments))
    });
    let (wide, narrow) = text::send(pending);

    (
        profiled.then(|| {
            disabled_button(
                Tone::Plain,
                widget::wide_or_narrow("Review with…".to_owned(), "Review".to_owned()),
                reason,
            )
        }),
        disabled_button(Tone::Primary, widget::wide_or_narrow(wide, narrow), reason),
    )
        .into_any()
}

/// Render a disabled button with `label` and `tooltip` as its `title`
/// attribute.
fn disabled_button(tone: Tone, label: impl RenderHtml + 'static, tooltip: &str) -> AnyView {
    button()
        .attr("type", "button")
        .class(format!("{} min-w-0 shrink", widget::button_class(tone)))
        .attr("disabled", true)
        .attr("title", tooltip.to_owned())
        .child(span().class("min-w-0 truncate").child(label))
        .into_any()
}

/// Render the **Send** button that opens the pass composer; disabled while
/// proposals wait for the reviewer's answer.
///
/// When the review is unbound, the composer also includes a conversation ID
/// input for the review's passes.
fn send(page: Page) -> AnyView {
    let (pending, proposals, bound) = page.review.with(|review| {
        review.as_ref().map_or((0, 0, false), |review| {
            (
                actions::pending(&review.comments),
                actions::proposals(&review.comments),
                review.conversation.is_some(),
            )
        })
    });
    if proposals > 0 {
        let (wide, narrow) = text::proposals_waiting(proposals);
        return disabled_button(
            Tone::Primary,
            widget::wide_or_narrow(wide, narrow),
            "Endorse, refer, or dismiss all proposals before sending a pass.",
        );
    }

    let (wide, narrow) = text::send(pending);
    widget::action(
        Tone::Primary,
        widget::wide_or_narrow(wide, narrow),
        move || {
            page.compose().open(Draft::pass(bound));
        },
    )
    .into_any()
}

/// Render the delegate button (for one profile) or profile picker (for multiple
/// profiles); returns `None` when no profiles are configured.
fn delegate(page: Page) -> Option<AnyView> {
    let profiles: Vec<Profile> = page
        .status
        .with(|status| status.as_ref().map(|status| status.profiles.clone()))?;
    let open = move |profile: &Profile| {
        page.compose()
            .open(Draft::delegate(profile.name.clone(), profile.label.clone()));
    };

    match profiles.as_slice() {
        [] => None,
        [only] => {
            let only = only.clone();
            let label = format!("Review with {}", only.label);
            Some(
                widget::action(
                    Tone::Plain,
                    widget::wide_or_narrow(label, "Review".to_owned()),
                    move || open(&only),
                )
                .into_any(),
            )
        }
        several => {
            // The first choice names nothing, so picking any profile is a
            // change the picker reports.
            let choices = iter::once(widget::Choice {
                value: String::new(),
                label: "Review with…".to_owned(),
                group: "",
            })
            .chain(several.iter().map(|profile| widget::Choice {
                value: profile.name.clone(),
                label: profile.label.clone(),
                group: "Profiles",
            }))
            .collect();
            let several = several.to_vec();
            Some(
                widget::picker(
                    "Review with a profile",
                    widget::Fit::Rigid,
                    widget::wide_or_narrow("Review with…".to_owned(), "Review".to_owned()),
                    String::new(),
                    choices,
                    move |name| {
                        if let Some(profile) = several.iter().find(|found| found.name == name) {
                            open(profile);
                        }
                    },
                )
                .into_any(),
            )
        }
    }
}

/// Request stopping `running`; ignored by the server if another run is active.
fn stop(page: Page, running: &Running) {
    let id = page.compose().id.get_value();
    let request = match running.kind {
        RunKind::Pass => StopRequest {
            pass: Some(running.number),
            delegation: None,
        },
        RunKind::Delegation => StopRequest {
            pass: None,
            delegation: Some(running.number),
        },
    };

    write::write(page, Call::post(client::stop_url(&id), &request));
}
