//! The review page's top bar: the review's title and the conversation its
//! passes run in, the file and the version or changes shown, the pass or
//! delegated review running or the one an automated review waits to start,
//! starting a delegated review, and sending to the assistant.
//!
//! Everything here is one row, on a phone too, where the title gives way and
//! the labels shorten.

use jp_review_api::{Automation, Detail};
use reactive_graph::{computed::Memo, prelude::*};
use tachys::{
    html::{
        element::{button, div, h1, header, span},
        event as ev,
    },
    prelude::*,
};

use super::{Page, controls, panel, with_shown, write};
use crate::{
    compose,
    dom::link,
    layout::{self, Site},
    route::{ReviewView, Route, Showing},
    text,
    widget::{self, Choice, Fit},
};

/// A speech bubble, for the button that shows the comments on a narrow screen.
const BUBBLE: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" aria-hidden="true"><path d="M4 5h16v11H10l-5 4v-4H4z"/></svg>"#;

/// The top bar, with the composer under its last button while `site` says a
/// pass is written there.
pub(super) fn top(page: Page, site: Memo<Option<Site>>) -> impl RenderHtml {
    header().class(widget::BAR).child((
        link(page.nav, Route::List, widget::HOME, "jp"),
        h1().class(widget::TITLE).child(move || {
            page.review
                .with(|review| review.as_ref().map(|review| review.head.title.clone()))
                .unwrap_or_default()
        }),
        move || bound(page),
        move || closed(page),
        move || files(page),
        move || showing(page),
        move || running(page),
        move || comments(page),
        // Container for the send controls and popover composer. Allows the send
        // button label to truncate rather than overflow narrow viewports.
        div()
            .class("relative flex min-w-0 items-center gap-2 max-sm:gap-1")
            .child((
                controls::controls(page),
                compose::at(page.compose(), site, Site::Send),
            )),
    ))
}

/// Render the bound conversation badge in the header when the review is bound
/// to a conversation; hidden on narrow viewports.
fn bound(page: Page) -> Option<impl RenderHtml> {
    let conversation = page
        .review
        .with(|review| review.as_ref()?.conversation.clone())?;

    Some(
        span()
            .class("shrink-0 text-xs text-muted max-lg:hidden")
            .child(text::conversation(&conversation)),
    )
}

/// That the review is closed, and takes no changes.
fn closed(page: Page) -> Option<impl RenderHtml> {
    write::closed(page).then(|| {
        span()
            .class("shrink-0 rounded bg-raised px-1.5 py-px text-xs font-medium text-muted")
            .child("Closed")
    })
}

/// The picker of the file shown, each file with how many of its comments are
/// not resolved; nothing for a review of one file.
fn files(page: Page) -> Option<impl RenderHtml> {
    let shown = page.shown.get()?;

    page.review.with(|review| {
        let review = review.as_ref()?;
        if review.head.files.len() < 2 {
            return None;
        }
        let choices = review
            .head
            .files
            .iter()
            .map(|path| Choice {
                value: path.clone(),
                label: text::file(path, layout::unresolved(&review.comments, path)),
                group: "",
            })
            .collect();
        let name = shown.rsplit('/').next().unwrap_or(&shown).to_owned();

        // The one thing in the bar that gives way on a narrow screen, where
        // the bar is otherwise wider than the screen.
        Some(widget::picker(
            "File",
            Fit::Shrinks,
            span()
                .class("max-w-28 min-w-0 truncate sm:max-w-72")
                .child(widget::wide_or_narrow(shown.clone(), name)),
            shown,
            choices,
            move |path| write::show_file(page, path, None),
        ))
    })
}

/// The picker of what the page shows of the file: it as a version holds it, or
/// what a pass or two versions changed in it.
fn showing(page: Page) -> Option<impl RenderHtml> {
    let view = page.view.get();

    page.review.with(|review| {
        let review = review.as_ref()?;
        let latest = review.versions.last()?.number;
        // The latest version is offered once, as the one the page moves on
        // from when a newer one is recorded.
        let now = match view.showing() {
            Showing::Version(version) if version == latest => Showing::Latest,
            Showing::Compare => compared(&view, &review.automations),
            other => other,
        };
        let (wide, narrow) = text::showing(now, latest);
        let nav = page.nav;

        Some(widget::picker(
            "What the page shows",
            Fit::Rigid,
            widget::wide_or_narrow(wide, narrow),
            now.value(),
            offered(review, latest),
            move |value| {
                if let Some(showing) = Showing::parse(&value) {
                    nav.go(Route::Review(view.show(showing)));
                }
            },
        ))
    })
}

/// Resolve a two-version comparison `view` to [`Showing::Automation`] when its
/// span matches one of `automations`, falling back to [`Showing::Compare`].
fn compared(view: &ReviewView, automations: &[Automation]) -> Showing {
    view.changes
        .and_then(|changes| {
            Showing::of_automation(changes.span, &layout::changed_automations(automations))
        })
        .unwrap_or(Showing::Compare)
}

/// What can be shown of a file of `review`, whose latest version is numbered
/// `latest`: each version, newest first, and then what each pass, each
/// automated review, and any two versions changed.
fn offered(review: &Detail, latest: u32) -> Vec<Choice> {
    let versions = review.versions.iter().rev().map(|version| {
        let showing = if version.number == latest {
            Showing::Latest
        } else {
            Showing::Version(version.number)
        };
        Choice {
            value: showing.value(),
            label: text::version(version, version.number == latest),
            group: "The file",
        }
    });
    // Only a pass that recorded the files has changes to show.
    let passes = review
        .passes
        .iter()
        .rev()
        .filter(|pass| {
            pass.ended
                .as_ref()
                .is_some_and(|ended| ended.version.is_some())
        })
        .map(|pass| Choice {
            value: Showing::Pass(pass.number).value(),
            label: text::pass(pass),
            group: "What changed",
        });
    let automations = layout::changed_automations(&review.automations)
        .into_iter()
        .rev()
        .map(|(number, [from, to])| Choice {
            value: Showing::Automation { number, from, to }.value(),
            label: format!("Automated review {number}"),
            group: "What changed",
        });
    let compare = (review.versions.len() > 1).then(|| Choice {
        value: Showing::Compare.value(),
        label: "Between two versions".to_owned(),
        group: "What changed",
    });

    versions
        .chain(passes)
        .chain(automations)
        .chain(compare)
        .collect()
}

/// Render the status badge for an active pass/delegated review or the countdown
/// to an automated review's scheduled next run.
fn running(page: Page) -> Option<impl RenderHtml> {
    let (running, upcoming) = page.status.with(|status| {
        let status = status.as_ref()?;
        let upcoming = status.automation.as_ref().and_then(|found| found.next);

        Some((status.running.clone(), upcoming))
    })?;
    let said = match (running, upcoming) {
        (Some(running), _) => span()
            .class("max-sm:sr-only")
            .child(text::running(&running))
            .into_any(),
        // A countdown reads on a narrow screen too: it is why the page waits.
        (None, Some(next)) => {
            let (wide, narrow) = text::upcoming(&next);
            widget::wide_or_narrow(wide, narrow).into_any()
        }
        (None, None) => return None,
    };

    Some(
        span()
            .class("flex shrink-0 items-center gap-1.5 text-sm font-medium text-accent")
            .attr("role", "status")
            .child((
                span()
                    .class("size-2 animate-pulse rounded-full bg-accent")
                    .attr("aria-hidden", "true"),
                said,
            )),
    )
}

/// The button that shows and hides the comments on a narrow screen, with how
/// many the file shown has; a wide screen shows them beside the file.
fn comments(page: Page) -> Option<impl RenderHtml> {
    let resolved = page.view.with(|view| view.resolved);
    let file = page.shown.get()?;
    let count = page.review.with(|review| {
        review.as_ref().map_or(0, |review| {
            with_shown(page, &file, |file| {
                layout::order(&review.comments, file, resolved).len()
            })
        })
    });
    let open = page.panel.get();

    Some(
        button()
            .attr("type", "button")
            .class(format!(
                "{} lg:hidden",
                widget::button_class(if open {
                    widget::Tone::Primary
                } else {
                    widget::Tone::Plain
                })
            ))
            .attr("aria-label", text::comments(count))
            .attr("aria-expanded", if open { "true" } else { "false" })
            .on(ev::click, move |_| {
                if open {
                    panel::shut(page);
                } else {
                    page.panel.set(true);
                }
            })
            .child((span().inner_html(BUBBLE), span().child(count.to_string()))),
    )
}
