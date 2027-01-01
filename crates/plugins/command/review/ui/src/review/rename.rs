//! Banner form for recording a tracked file's new path after it moves.
//!
//! Each poll includes tracked files missing from the working tree.
//! Submitting the form calls `POST /api/reviews/{id}/renames` without moving
//! files on disk.

use jp_review_api::{RenameRequest, Renamed};
use leptos_dom::helpers::event_target_value;
use reactive_graph::{computed::Memo, prelude::*, signal::RwSignal, spawn_local};
use tachys::{
    html::{
        element::{self, button, input},
        event as ev,
    },
    prelude::*,
};
use web_sys::SubmitEvent;

use super::{Page, write};
use crate::{
    client::{self, Call},
    route::{ReviewView, Route},
    widget::{self, Tone},
};

/// Return the displayed file path when it is missing from the working tree and
/// the review is writable.
///
/// Memoized so polls do not remount the form or discard the user's in-progress
/// input.
pub(super) fn missing_file(page: Page) -> Memo<Option<String>> {
    Memo::new(move |_| {
        let file = page.shown.get()?;
        let missing = page.status.with(|status| {
            status
                .as_ref()
                .is_some_and(|status| status.missing.contains(&file))
        });

        (missing && write::writable(page)).then_some(file)
    })
}

/// Render the form to enter the new path for `from` (bound to `to`) and record
/// the rename.
pub(super) fn form(page: Page, from: String, to: RwSignal<String>) -> impl RenderHtml {
    let submit = move |event: SubmitEvent| {
        event.prevent_default();
        record(page, from.clone(), to);
    };

    element::form()
        .class("flex w-full flex-wrap items-center gap-2")
        .on(ev::submit, submit)
        .child((
            input()
                .class(format!("{} min-w-0 flex-1 font-mono", widget::INPUT))
                .attr("type", "text")
                .attr("aria-label", "New file path")
                .attr("placeholder", "docs/new-name.md")
                .attr("autocapitalize", "off")
                .attr("spellcheck", "false")
                .prop("value", move || to.get())
                .on(ev::input, move |event| {
                    to.set(event_target_value(&event));
                }),
            button()
                .attr("type", "submit")
                .class(widget::button_class(Tone::Plain))
                .child("Record rename"),
        ))
}

/// Send `POST /api/reviews/{id}/renames` for `from` to `to`, then navigate to
/// the renamed file at the latest version.
fn record(page: Page, from: String, to: RwSignal<String>) {
    let path = to.get_untracked().trim().to_owned();
    if path.is_empty() {
        return;
    }
    let id = page.compose().id.get_value();
    let call = Call::post(client::renames_url(&id), &RenameRequest { from, to: path });

    spawn_local(async move {
        let answer = client::send::<Renamed>(call).await;
        if page.gone() {
            return;
        }
        match answer {
            Ok(renamed) => {
                to.set(String::new());
                let view = page.view.get_untracked();
                page.nav.go(Route::Review(ReviewView {
                    file: view.file.as_ref().map(|_| renamed.to),
                    version: None,
                    changes: None,
                    ..view
                }));
                page.notice.set(None);
                page.compose().refreshed();
            }
            Err(error) => page.notice.set(Some(error)),
        }
    });
}
