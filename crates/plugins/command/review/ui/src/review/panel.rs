//! The review page's comments: a card for each comment on the file shown, the
//! passes sent, the delegated reviews run, and the automated reviews so far,
//! answering every proposal at once, and where a comment on no passage is
//! started and written.
//!
//! On a wide screen they are a column beside the file, which stays in view
//! while the file scrolls.
//! On a narrow one they are a sheet over the bottom of the screen, which the
//! top bar's button and a tap on a comment's passage show.

use jp_review_api::{Automation, Comment, Delegation, Pass, Profile};
use reactive_graph::{computed::Memo, prelude::*, signal::RwSignal};
use tachys::{
    html::{
        element::{aside, button, details, div, h2, li, p, section, span, summary, ul},
        event as ev,
    },
    prelude::*,
};

use super::{Page, progress, with_shown, write};
use crate::{
    card::card,
    compose,
    composer::Answer,
    dom::{self, link},
    layout::{self, Site},
    route::{ReviewView, Route, Showing},
    text,
    widget::{self, Tone},
};

/// The classes of the comments: a sheet on a narrow screen, and a column of the
/// page's grid on a wide one, as tall as the window under the top bar.
const PANEL: &str = "overflow-y-auto border-line max-lg:fixed max-lg:inset-x-0 max-lg:bottom-0 \
                     max-lg:z-30 max-lg:max-h-[55dvh] max-lg:rounded-t-xl max-lg:border-t \
                     max-lg:bg-canvas max-lg:pb-[env(safe-area-inset-bottom)] \
                     max-lg:shadow-[0_-8px_24px_rgb(0_0_0/0.18)] lg:sticky lg:top-12 \
                     lg:col-start-2 lg:row-start-1 lg:h-[calc(100dvh-3rem)] lg:self-start \
                     lg:border-l lg:pl-4 toc:col-start-3";

/// The classes of what the buttons of the comments' heading open, right under
/// the heading, where it stays in view as the heading does.
/// It takes no room while it holds nothing.
const OPENED: &str = "sticky top-12 z-10 bg-canvas px-3 lg:px-0";

/// The comments on the file shown, with the composer under their heading while
/// `site` says it is drawn there.
pub(super) fn panel(page: Page, site: Memo<Option<Site>>) -> impl RenderHtml {
    // Whether the reader is asked what a new comment is on.
    let scoping = RwSignal::new(false);

    aside()
        .class(move || {
            // A review that hasn't been read has no comments to show.
            if page.review.with(Option::is_none) {
                "hidden".to_owned()
            } else if page.panel.get() {
                PANEL.to_owned()
            } else {
                format!("{PANEL} max-lg:hidden")
            }
        })
        .attr("aria-label", "Comments")
        .child((
            head(page, scoping),
            div().class(OPENED).child((
                move || settle(page),
                move || write::scope(page, scoping),
                compose::at(page.compose(), site, Site::Comments),
            )),
            div().class("flex flex-col gap-2 px-3 pb-4 lg:px-0").child((
                move || automations(page),
                move || delegations(page),
                move || passes(page),
                move || progress::changed(page),
                move || cards(page),
            )),
        ))
}

/// Close the comments sheet.
///
/// On narrow screens this also clears the selected comment so its thread sheet
/// does not immediately replace the comments sheet.
pub(super) fn shut(page: Page) {
    page.panel.set(false);
    if !dom::wide() {
        page.picked.set(None);
    }
}

/// The heading of the comments, which stays at their top: whether resolved ones
/// are listed, starting a comment, and hiding the sheet.
fn head(page: Page, scoping: RwSignal<bool>) -> impl RenderHtml {
    div()
        .class("sticky top-0 z-10 flex h-12 items-center gap-1 bg-canvas px-3 lg:px-0")
        .child((
            h2().class("mr-1 text-sm font-semibold").child("Comments"),
            move || resolved(page),
            span().class("flex-1"),
            move || write::add_comment(page, scoping),
            button()
                .attr("type", "button")
                .class(format!(
                    "{} lg:hidden",
                    widget::small_button_class(Tone::Quiet)
                ))
                .on(ev::click, move |_| shut(page))
                .child("Close"),
        ))
}

/// The switch between listing resolved comments and not; nothing while the page
/// has none.
fn resolved(page: Page) -> Option<impl RenderHtml> {
    let view = page.view.get();
    let file = page.shown.get()?;
    let count = page.review.with(|review| {
        review
            .as_ref()
            .map_or(0, |review| layout::resolved(&review.comments, &file))
    });
    let label = text::resolved(count, view.resolved);
    let to = Route::Review(ReviewView {
        resolved: !view.resolved,
        ..view
    });

    (count > 0).then(|| link(page.nav, to, widget::small_button_class(Tone::Quiet), label))
}

/// Render the bulk action row (**Endorse all**, **Refer all**, **Dismiss all**)
/// for proposals listed on the current file.
///
/// Returns `None` when no proposals are listed or the review is not writable.
/// Each button opens the composer for an optional shared note.
fn settle(page: Page) -> Option<impl RenderHtml> {
    let file = page.shown.get()?;
    let listed = page.review.with(|review| {
        review.as_ref().map_or_default(|review| {
            with_shown(page, &file, |file| {
                layout::proposals(&review.comments, file)
            })
        })
    });
    if listed.is_empty() || !write::writable(page) {
        return None;
    }
    let referring = listed.clone();
    let dismissing = listed.clone();

    Some(
        div()
            .class("flex flex-wrap items-center gap-2 pb-2 text-sm text-muted")
            .child((
                span().class("mr-auto").child(text::waiting(listed.len())),
                widget::small_action(Tone::Plain, "Endorse all", move || {
                    write::settle(page, Answer::Endorse, listed.clone());
                }),
                widget::small_action(Tone::Plain, "Refer all", move || {
                    write::settle(page, Answer::Refer, referring.clone());
                }),
                widget::small_action(Tone::Quiet, "Dismiss all", move || {
                    write::settle(page, Answer::Dismiss, dismissing.clone());
                }),
            )),
    )
}

/// The automated reviews so far: where the latest stands, or why it ended, with
/// a link to what it changed, and the ones before it folded away; nothing for a
/// review that has had none.
fn automations(page: Page) -> Option<impl RenderHtml> {
    let view = page.view.get();
    let automations: Vec<Automation> = page.review.with(|review| {
        review
            .as_ref()
            .map_or_default(|review| review.automations.clone())
    });
    let changed = layout::automated(&automations);
    let (last, earlier) = automations.split_last()?;

    let earlier = (!earlier.is_empty()).then(|| {
        details().class("text-sm").child((
            summary()
                .class("cursor-pointer py-1 text-muted select-none")
                .child(format!("Earlier automated reviews ({})", earlier.len())),
            div().class("flex flex-col gap-2 py-1").child(
                earlier
                    .iter()
                    .rev()
                    .map(|automation| automation_outcome(page, &view, automation, &changed))
                    .collect::<Vec<_>>(),
            ),
        ))
    });

    Some((automation_outcome(page, &view, last, &changed), earlier))
}

/// Where `automation` stands, or why it ended, under a heading naming it, with
/// a link to what it changed when it is among `changed`, the automated reviews
/// that changed the files ([`layout::automated`]).
fn automation_outcome(
    page: Page,
    view: &ReviewView,
    automation: &Automation,
    changed: &[(u32, [u32; 2])],
) -> impl RenderHtml + use<> {
    let number = automation.number;
    let changes = changed
        .iter()
        .find(|(found, _)| *found == number)
        .map(|(_, [from, to])| {
            let showing = Showing::Automation {
                number,
                from: *from,
                to: *to,
            };
            link(
                page.nav,
                Route::Review(view.show(showing)),
                widget::LINK,
                "What changed",
            )
        });

    section()
        .class("rounded-lg border border-dotted border-line p-3 text-sm")
        .child((
            div()
                .class("flex items-center justify-between gap-2")
                .child((
                    span()
                        .class("font-semibold")
                        .child(format!("Automated review {number}")),
                    changes,
                )),
            p().class("mt-1.5 text-muted")
                .child(text::automation(automation)),
        ))
}

/// The delegated reviews run so far: how the latest ended, which opens to the
/// delegate's closing message, and the ones before it folded away, each opening
/// to its own; nothing for a review that has had none.
fn delegations(page: Page) -> Option<impl RenderHtml> {
    let profiles: Vec<Profile> = page.status.with(|status| {
        status
            .as_ref()
            .map_or_default(|status| status.profiles.clone())
    });
    let labelled: Vec<(Delegation, String)> = page.review.with(|review| {
        review.as_ref().map_or_default(|review| {
            review
                .delegations
                .iter()
                .map(|delegation| {
                    let label = profiles
                        .iter()
                        .find(|profile| profile.name == delegation.profile)
                        .map_or_else(
                            || delegation.profile.clone(),
                            |profile| profile.label.clone(),
                        );
                    (delegation.clone(), label)
                })
                .collect()
        })
    });
    let ((last, label), earlier) = labelled.split_last()?;

    let earlier = (!earlier.is_empty()).then(|| {
        details().class("text-sm").child((
            summary()
                .class("cursor-pointer py-1 text-muted select-none")
                .child(format!("Earlier delegated reviews ({})", earlier.len())),
            div().class("flex flex-col gap-2 py-1").child(
                earlier
                    .iter()
                    .rev()
                    .map(|(delegation, label)| delegation_outcome(delegation, label))
                    .collect::<Vec<_>>(),
            ),
        ))
    });

    Some((delegation_outcome(last, label), earlier))
}

/// How `delegation`, run under the profile reading as `label`, ended.
fn delegation_outcome(delegation: &Delegation, label: &str) -> impl RenderHtml + use<> {
    let ended = delegation.ended.as_ref();

    outcome(
        "border-dashed",
        span()
            .class("font-semibold")
            .child(text::delegation(delegation, label))
            .into_any(),
        ended.and_then(|ended| ended.error.clone()),
        ended.and_then(|ended| ended.answer.clone()),
    )
}

/// How a pass or delegated review ended: `heading`, then the error it ended
/// with, shown at once, and its closing message, folded under the heading.
///
/// Opened, the message shows whole: the comments column scrolls, and a box of
/// its own that scrolled too would put one scroll bar inside another.
fn outcome(
    border: &'static str,
    heading: AnyView,
    error: Option<String>,
    answer: Option<String>,
) -> impl RenderHtml + use<> {
    let class = format!("rounded-lg border {border} border-line p-3 text-sm");
    let error = error.map(|error| p().class("mt-1.5 text-danger").child(error));
    let Some(answer) = answer else {
        return section().class(class).child((heading, error)).into_any();
    };

    details()
        .class(class)
        .child((
            summary().class("cursor-pointer select-none").child(heading),
            error,
            p().class("mt-1.5 whitespace-pre-wrap text-muted")
                .child(answer),
        ))
        .into_any()
}

/// The passes sent so far: how the last one ended, which opens to the
/// assistant's closing message, and the ones before it folded away.
fn passes(page: Page) -> Option<impl RenderHtml> {
    let view = page.view.get();
    let passes: Vec<Pass> = page.review.with(|review| {
        review
            .as_ref()
            .map_or_default(|review| review.passes.clone())
    });
    let (last, earlier) = passes.split_last()?;
    let ended = last.ended.as_ref();

    let earlier = (!earlier.is_empty()).then(|| {
        details().class("text-sm").child((
            summary()
                .class("cursor-pointer py-1 text-muted select-none")
                .child(format!("Earlier passes ({})", earlier.len())),
            ul().class("flex flex-col gap-1 py-1").child(
                earlier
                    .iter()
                    .rev()
                    .map(|pass| {
                        li().class("flex items-center justify-between gap-2")
                            .child((span().child(text::pass(pass)), changes(page, &view, pass)))
                    })
                    .collect::<Vec<_>>(),
            ),
        ))
    });

    let heading = span()
        .class("inline-flex w-[calc(100%-1rem)] items-center justify-between gap-2")
        .child((
            span().class("font-semibold").child(text::pass(last)),
            changes(page, &view, last),
        ))
        .into_any();

    Some((
        outcome(
            "",
            heading,
            ended.and_then(|ended| ended.error.clone()),
            ended.and_then(|ended| ended.answer.clone()),
        ),
        earlier,
    ))
}

/// A link to what `pass` changed in the file shown; nothing for a pass that
/// runs, or ended without the files recorded.
fn changes(page: Page, view: &ReviewView, pass: &Pass) -> Option<impl RenderHtml + use<>> {
    pass.ended.as_ref()?.version?;

    Some(link(
        page.nav,
        Route::Review(view.show(Showing::Pass(pass.number))),
        widget::LINK,
        "What changed",
    ))
}

/// A card for each comment on the file shown, in the order [`layout::order`]
/// lists them.
fn cards(page: Page) -> AnyView {
    let view = page.view.get();
    let Some(file) = page.shown.get() else {
        return ().into_any();
    };
    let Some(comments) = page
        .review
        .with(|review| review.as_ref().map(|review| review.comments.clone()))
    else {
        return ().into_any();
    };

    let order = with_shown(page, &file, |file| {
        layout::order(&comments, file, view.resolved)
    });
    if order.is_empty() {
        return p()
            .class("py-2 text-sm text-muted")
            .child(nothing(page, &comments, &file))
            .into_any();
    }

    let act = write::actor(page);
    order
        .into_iter()
        .map(|index| {
            card(
                page.nav,
                comments[index].clone(),
                &view,
                act.clone(),
                page.picked,
            )
        })
        .collect::<Vec<_>>()
        .into_any()
}

/// What the comments say while none of `comments` is listed on the page of
/// `file`.
fn nothing(page: Page, comments: &[Comment], file: &str) -> &'static str {
    if layout::resolved(comments, file) > 0 {
        return "Every comment here is resolved.";
    }
    if write::writable(page) {
        return "No comments yet. Select text in the file to comment on it.";
    }

    "No comments."
}
