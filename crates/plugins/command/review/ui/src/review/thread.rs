//! What sits in the file's text, right under a passage of it: the thread of the
//! comment picked, and the composer while it writes about that passage.
//! On a narrow screen, the thread of the comment picked shows in a sheet over
//! the bottom of the screen instead ([`sheet`]).
//!
//! [`layout::inline`] decides what sits there, [`host`] draws it in one element
//! outside the file's text, and [`seat()`] moves that element under the
//! passage.
//! The element is moved rather than drawn in place, since the file's text is
//! HTML the server rendered, which each block holds as it came.

use jp_review_api::Comment;
use leptos_dom::helpers::request_animation_frame;
use reactive_graph::{computed::Memo, effect::Effect, prelude::*};
use tachys::{html::element::div, prelude::*};

use super::{Page, seat_under, with_shown, with_shown_untracked, write};
use crate::{
    actions,
    card::thread,
    compose::{self, PLAIN},
    dom, highlight,
    layout::{self, Inline, Site},
    seat::{self, Order},
};

/// What sits in the file's text, on a screen wide enough for the text to stay
/// readable around it.
///
/// A narrow screen shows a thread with the other comments, and keeps the
/// composer in a sheet above the on-screen keyboard.
pub(super) fn inline(page: Page) -> Memo<Option<Inline>> {
    let kind = compose::kind(page.compose());

    Memo::new(move |_| {
        let changes = page.view.with(|view| view.changes.is_some());
        let file = page.shown.get()?;
        let shown = page
            .file
            .with(|file| Some(file.as_ref()?.as_ref().ok()?.version))?;
        let picked = page.picked.get();

        let inline = kind.with(|kind| {
            page.review.with(|review| {
                let review = review.as_ref()?;
                with_shown(page, &file, |file| {
                    layout::inline(kind.as_ref(), picked, &review.comments, file, [
                        shown,
                        review.version,
                    ])
                })
            })
        });

        // The width is no signal: read after every signal, so a change to any
        // of them reads it again once the window crossed the breakpoint.
        inline.filter(|_| dom::wide() && !changes)
    })
}

/// Return whether selecting comment `number` shows its thread: inline in the
/// file pane on a wide screen, rather than keeping an open composer in place,
/// and in its sheet ([`sheet`]) on a narrow one, which shows while nothing else
/// holds the bottom of the screen.
pub(super) fn would_show(page: Page, number: u32) -> bool {
    let compose = page.compose();
    let sheet_taken = page.panel.get_untracked()
        || compose.draft.with_untracked(Option::is_some)
        || compose.moving.with_untracked(Option::is_some)
        || compose.pending.with_untracked(Option::is_some);
    if !dom::wide() && sheet_taken {
        return false;
    }
    let Some(file) = page.shown.get_untracked() else {
        return false;
    };
    let Some(shown) = page
        .file
        .with_untracked(|file| Some(file.as_ref()?.as_ref().ok()?.version))
    else {
        return false;
    };
    let placed = page.compose().draft.with_untracked(|draft| {
        page.review.with_untracked(|review| {
            let review = review.as_ref()?;
            let kind = draft.as_ref().map(|draft| &draft.kind);
            with_shown_untracked(page, &file, |file| {
                layout::inline(kind, Some(number), &review.comments, file, [
                    shown,
                    review.version,
                ])
            })
        })
    });

    matches!(placed, Some(Inline::Thread { number: thread, .. }) if thread == number)
}

/// The element that sits in the file's text, holding what `inline` says: the
/// thread, and the composer under it or in its place, while `site` says the
/// composer is drawn in the file.
pub(super) fn host(
    page: Page,
    inline: Memo<Option<Inline>>,
    site: Memo<Option<Site>>,
) -> impl RenderHtml {
    let compose = page.compose();
    // The comment whose thread shows, which changes less often than the
    // comment itself does.
    let shown = Memo::new(move |_| match inline.get() {
        Some(Inline::Thread { number, .. }) => Some(number),
        Some(Inline::Composer(_)) | None => None,
    });

    div().node_ref(compose.host).class(PLAIN).child((
        move || shown.get().map(|number| card(page, number)),
        compose::at(compose, site, Site::File),
    ))
}

/// Bottom sheet container for the selected comment's thread on narrow screens,
/// matching the comments sheet height so the file scrolls passages clear of it.
const SHEET: &str = "fixed inset-x-0 bottom-0 z-30 max-h-[55dvh] overflow-y-auto rounded-t-xl \
                     border-t border-line bg-canvas px-3 pt-3 \
                     pb-[calc(0.75rem+env(safe-area-inset-bottom))] \
                     shadow-[0_-8px_24px_rgb(0_0_0/0.18)] lg:hidden";

/// Render the selected comment's thread in a bottom sheet on narrow screens
/// when the comments sheet is closed.
///
/// Defers to other bottom-anchored UI (the composer sheet, selection toolbar,
/// or move-mode toolbar).
pub(super) fn sheet(page: Page, site: Memo<Option<Site>>) -> impl RenderHtml {
    let compose = page.compose();
    let shown = Memo::new(move |_| {
        let picked = page.picked.get();
        let panel = page.panel.get();
        let composing = site.get() == Some(Site::Sheet);
        let moving = compose.moving.with(Option::is_some);
        let pending = compose.pending.with(Option::is_some);

        // The width is no signal: read after every signal, so a change to any
        // of them reads it again once the window crossed the breakpoint.
        if dom::wide() || panel || composing || moving || pending {
            return None;
        }

        picked
    });

    move || {
        shown.get().map(|number| {
            div()
                .class(SHEET)
                .attr("role", "region")
                .attr("aria-label", "Selected comment")
                .child(card(page, number))
        })
    }
}

/// Render the inline thread for comment `number`, including controls to follow
/// any links in its passage.
fn card(page: Page, number: u32) -> impl RenderHtml {
    move || {
        let view = page.view.get();
        let comment = page.review.with(|review| {
            review
                .as_ref()?
                .comments
                .iter()
                .find(|comment| actions::number(comment) == Some(number))
                .cloned()
        })?;
        let links = links(page, &comment)
            .into_iter()
            .map(|href| {
                let follow = href.clone();
                (href, move || write::open(page, &follow))
            })
            .collect();

        Some(thread(
            page.nav,
            comment,
            &view,
            write::actor(page),
            move || {
                page.picked.set(None);
            },
            links,
        ))
    }
}

/// Collect unique link `href`s overlapping `comment`'s passage in the rendered
/// file pane.
fn links(page: Page, comment: &Comment) -> Vec<String> {
    let (Some(pane), Some(file)) = (page.pane.get_untracked(), page.shown.get_untracked()) else {
        return vec![];
    };
    let Some(passage) = with_shown_untracked(page, &file, |file| layout::passage(comment, file))
    else {
        return vec![];
    };
    let spans = highlight::spans(&pane);
    let hrefs: Vec<Option<String>> = spans
        .iter()
        .map(|(element, _)| {
            element
                .closest(write::LINK)
                .ok()
                .flatten()?
                .get_attribute("href")
        })
        .collect();
    let placed: Vec<_> = hrefs
        .iter()
        .zip(&spans)
        .map(|(href, (_, span))| (href.as_deref(), [span.start, span.end]))
        .collect();

    layout::links_in(&placed, passage)
}

/// Keep the element [`host`] draws under the passage `inline` names, and out of
/// the file's text while it names none; and hand the composer the keyboard each
/// time it is opened.
pub(super) fn seat(page: Page, inline: Memo<Option<Inline>>) {
    let compose = page.compose();

    Effect::new(move |before: Option<u32>| {
        let opened = compose.opened.get();
        let focus = before.is_some_and(|before| before != opened);
        let bytes = inline.get().map(Inline::bytes);
        page.pane.track();
        page.stage.track();
        // Either changing draws the file's text again, without the element.
        page.file.track();
        page.view.track();

        // Once the browser has drawn the file and the composer, which the
        // effect may run before.
        drop(request_animation_frame(move || {
            place(page, bytes);
            if focus {
                compose.focus();
            }
        }));

        opened
    });
}

/// Position the inline [`host`] element under the passage ending at `under`, or
/// park it outside the file pane when `under` is `None`.
///
/// Leaves the DOM untouched if the element is already in place.
pub(super) fn place(page: Page, under: Option<[usize; 2]>) {
    let (Some(host), Some(stage)) = (
        page.compose().host.get_untracked(),
        page.stage.get_untracked(),
    ) else {
        return;
    };
    // Place the thread above the read-progress line when both share a seat;
    // in a code block, right under the line it is about, the rest of the block
    // under it.
    let under = under.map(|bytes| (bytes, Order::First));
    drop(seat_under(
        page,
        &host,
        page.pane.get_untracked().as_ref(),
        &stage,
        under,
        seat::under_line,
    ));
}
