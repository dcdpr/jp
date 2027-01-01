//! Recording that the file shown moved: what tells the page the working tree no
//! longer holds the file, and the form that names the path it is at now.
//!
//! The server lists the tracked files the working tree holds nothing at with
//! every poll, and records a rename once told where a file went.
//! The page moves no file itself.

use jp_review_api::{RenameRequest, Renamed};
use leptos_dom::helpers::event_target_value;
use reactive_graph::{computed::Memo, prelude::*, signal::RwSignal, spawn_local};
use tachys::{
    html::{
        element::{button, form, input},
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

/// The file shown, when the working tree no longer holds it and the review
/// takes changes: the file a rename can be recorded for.
///
/// A memo, so what is drawn for it stays as it is from one poll to the next,
/// and a path being typed is kept.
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

/// The field the path `from` moved to is typed in, which `to` holds, and the
/// button that records the rename.
pub(super) fn form_for(page: Page, from: String, to: RwSignal<String>) -> impl RenderHtml {
    let submit = move |event: SubmitEvent| {
        event.prevent_default();
        record(page, from.clone(), to);
    };

    form()
        .class("flex w-full flex-wrap items-center gap-2")
        .on(ev::submit, submit)
        .child((
            input()
                .class(format!("{} min-w-0 flex-1 font-mono", widget::INPUT))
                .attr("type", "text")
                .attr("aria-label", "The path the file is at now")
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
                .child("Record the rename"),
        ))
}

/// Ask the server to record that `from` is at the path `to` holds, then show
/// the file at that path in the version the rename recorded.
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
