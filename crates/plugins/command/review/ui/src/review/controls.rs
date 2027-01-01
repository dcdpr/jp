//! The top bar's controls: starting a delegated review, which its composer can
//! turn into an automated one, sending the comments that wait to the assistant,
//! stopping the pass or delegated review the server runs, cancelling the
//! automated review it drives while that waits, and opening a closed review
//! again.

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

/// The top bar's controls: starting a delegated review and sending the comments
/// that wait to the assistant, or stopping the pass or delegated review this
/// server runs, or cancelling the automated review it drives while that waits;
/// and opening a closed review again.
///
/// While a pass or delegated review runs, neither is started: the two hold the
/// same lock.
/// While an automated review runs, nothing is started either: a pass or
/// delegated review the reviewer started would end it.
pub(super) fn controls(page: Page) -> impl RenderHtml {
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
        let (running, automation) = page.status.with(|status| {
            status.as_ref().map_or((None, None), |status| {
                (status.running.clone(), status.automation.clone())
            })
        });

        Some(match (running, automation) {
            (None, None) => (delegate(page), send(page)).into_any(),
            // Stopping a run an automated review started ends that automated
            // review too.
            (Some(running), _) if running.stoppable => {
                widget::action(Tone::Plain, "Stop", move || {
                    stop(page, &running);
                })
                .into_any()
            }
            (None, Some(automation)) if automation.stoppable => {
                widget::action(Tone::Plain, "Cancel", move || {
                    cancel(page, automation.number);
                })
                .into_any()
            }
            _ => ().into_any(),
        })
    }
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
        return button()
            .attr("type", "button")
            .class(format!(
                "{} min-w-0 shrink",
                widget::button_class(Tone::Primary)
            ))
            .attr("disabled", true)
            .attr(
                "title",
                "Endorse, refer, or dismiss all proposals before sending a pass.",
            )
            .child(
                span()
                    .class("min-w-0 truncate")
                    .child(widget::wide_or_narrow(wide, narrow)),
            )
            .into_any();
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

/// What starts a delegated review: a button for the one profile configured, or
/// a picker of several; nothing when none is.
///
/// The composer it opens can start an automated review in the delegated
/// review's place, when the server says what an automated review runs with.
fn delegate(page: Page) -> Option<AnyView> {
    let (profiles, defaults) = page.status.with(|status| {
        let status = status.as_ref()?;

        Some((status.profiles.clone(), status.automate))
    })?;
    let open = move |profile: &Profile| {
        page.compose().open(Draft::delegate(
            profile.name.clone(),
            profile.label.clone(),
            defaults,
        ));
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
        several => Some(profile_picker(several.to_vec(), open).into_any()),
    }
}

/// The picker of the profiles a delegated review can run under, which runs
/// `open` with the one picked.
fn profile_picker(profiles: Vec<Profile>, open: impl Fn(&Profile) + 'static) -> impl RenderHtml {
    // The first choice names nothing, so picking any profile is a change the
    // picker reports.
    let choices = iter::once(widget::Choice {
        value: String::new(),
        label: "Review with…".to_owned(),
        group: "",
    })
    .chain(profiles.iter().map(|profile| widget::Choice {
        value: profile.name.clone(),
        label: profile.label.clone(),
        group: "Profiles",
    }))
    .collect();

    widget::picker(
        "Review with a profile",
        widget::Fit::Rigid,
        widget::wide_or_narrow("Review with…".to_owned(), "Review".to_owned()),
        String::new(),
        choices,
        move |name| {
            if let Some(profile) = profiles.iter().find(|found| found.name == name) {
                open(profile);
            }
        },
    )
}

/// Stop `running`; the server stops nothing when something else runs by then.
fn stop(page: Page, running: &Running) {
    let id = page.compose().id.get_value();
    let request = match running.kind {
        RunKind::Pass => StopRequest {
            pass: Some(running.number),
            ..StopRequest::default()
        },
        RunKind::Delegation => StopRequest {
            delegation: Some(running.number),
            ..StopRequest::default()
        },
    };

    write::write(page, Call::post(client::stop_url(&id), &request));
}

/// End the automated review `number` while it waits to start its next run; the
/// server ends nothing when another runs by then.
fn cancel(page: Page, number: u32) {
    let id = page.compose().id.get_value();
    let request = StopRequest {
        automation: Some(number),
        ..StopRequest::default()
    };

    write::write(page, Call::post(client::stop_url(&id), &request));
}
