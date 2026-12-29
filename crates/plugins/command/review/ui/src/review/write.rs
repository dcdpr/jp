//! What the review page asks the server to change, and what it reads of the
//! reader's hand in the file: the selection a comment is offered for, the
//! passage or the link a click falls on, and the card a click picks.

use std::{cell::Cell, iter, rc::Rc, time::Duration};

use jp_review_api::{
    AnchorRequest, Comment, Draft as Drafted, Profile, Recorded, RunKind, Running, State,
    StopRequest,
};
use leptos_dom::helpers::{TimeoutHandle, set_timeout, window_event_listener_untyped};
use reactive_graph::{
    computed::Memo, effect::Effect, owner::on_cleanup, prelude::*, signal::RwSignal, spawn_local,
};
use serde_json::Value;
use tachys::{
    html::{
        element::{button, div, span},
        event as ev,
    },
    prelude::*,
};
use wasm_bindgen::JsCast;
use web_sys::{Element, Event, KeyboardEvent, MouseEvent, Node, PointerEvent};

use super::{Page, Reveal, thread, with_shown_untracked};
use crate::{
    actions::{self, Action},
    capture,
    card::{self, Actor},
    client::{self, Call},
    compose::{Mark, PLAIN, Pending, SETTLE},
    composer::{Answer, Draft, Target},
    dom::{self, document_listener},
    layout::{self, Outside, Site},
    link,
    popover::{Anchor, Point, Rect},
    route::{ReviewView, Route},
    seat, selection, text,
    widget::{self, Tone},
};

/// The selector of a link in the file's text.
pub(super) const LINK: &str = "a[href]";

/// CSS selector for interactive elements outside the file pane whose clicks do
/// not deselect the active comment.
const KEEPS_PICK: &str =
    "article, [role=dialog], [role=group], a, button, input, select, textarea, label, summary";

/// How long after a mouse lets go of a selection the selection is read: once
/// the browser has settled what the drag selected.
const RELEASED: Duration = Duration::from_millis(10);

/// For how long after a mouse let go a selection counts as the one the mouse
/// made, in milliseconds; one read later was made some other way.
const RELEASE_WINDOW: f64 = 1000.0;

/// Half the height of a line of the file's text, in CSS pixels: how far over
/// and under a click the line clicked on reaches.
const HALF_LINE: f64 = 14.0;

/// Whether the review takes changes.
pub(super) fn writable(page: Page) -> bool {
    page.review.with(|review| {
        review
            .as_ref()
            .is_some_and(|review| review.head.status == State::Open)
    })
}

/// What a card does with its comment, while the review takes changes.
pub(super) fn actor(
    page: Page,
) -> Option<Actor<impl Fn(Action, &Comment) + Clone + Send + Sync + 'static>> {
    let unmovable_replies = page.review.with_untracked(|review| {
        review
            .as_ref()
            .map_or_default(|review| actions::unmovable_replies(&review.comments))
    });

    writable(page).then_some(Actor {
        act: move |action: Action, comment: &Comment| act(page, action, comment),
        moving: page.compose().moving,
        unmovable_replies,
    })
}

/// Do `action` with `comment`: open the composer on it, or ask the server.
fn act(page: Page, action: Action, comment: &Comment) {
    let Some(number) = actions::number(comment) else {
        return;
    };
    let id = page.compose().id.get_value();

    match action {
        // Picked too, so the comment's thread shows once the composer closes.
        Action::Edit => {
            if let Some(draft) = Draft::edit(comment) {
                page.picked.set(Some(number));
                page.compose().open(draft);
            }
        }
        Action::Reply | Action::EditReply => {
            if let Some(draft) = Draft::reply(comment) {
                page.picked.set(Some(number));
                page.compose().open(draft);
            }
        }
        Action::Withdraw => withdraw(page, &id, number, Drafted::Comment),
        Action::WithdrawReply => withdraw(page, &id, number, Drafted::Reply),
        Action::Move => start_move(page, actions::move_target(comment).unwrap_or(number)),
        Action::MoveOntoChange => move_onto_change(page, &id, comment),
        Action::Resolve => write(page, Call::post_empty(client::resolve_url(&id, number))),
        Action::Reopen => write(
            page,
            Call::post_empty(client::reopen_comment_url(&id, number)),
        ),
        Action::Apply => write(page, Call::post_empty(client::apply_url(&id, number))),
        Action::Reject => write(page, Call::post_empty(client::reject_url(&id, number))),
        Action::Endorse => answer(page, comment, number, Answer::Endorse),
        Action::Refer => answer(page, comment, number, Answer::Refer),
        Action::Dismiss => answer(page, comment, number, Answer::Dismiss),
    }
}

/// Open the composer to apply `answer` to proposal `comment` (`number`) so the
/// reviewer can attach an optional note before submitting.
fn answer(page: Page, comment: &Comment, number: u32, answer: Answer) {
    if let Some(draft) = Draft::answer(comment, answer) {
        page.picked.set(Some(number));
        page.compose().open(draft);
    }
}

/// Toggle move mode for comment `number` so the next text selection offers to
/// move it there.
///
/// Calls [`pick`] so a changes view switches back to the file view where text
/// can be selected.
fn start_move(page: Page, number: u32) {
    let moving = page.compose().moving;
    if moving.get_untracked() == Some(number) {
        return moving.set(None);
    }

    pick(page, number);
    moving.set(Some(number));
    // Close the comments sheet on narrow screens so the file is visible for
    // text selection.
    if !dom::wide() {
        page.panel.set(false);
    }
}

/// Move outdated `comment` in review `id` onto its replacement lines in the
/// displayed version ([`layout::onto_change`]).
fn move_onto_change(page: Page, id: &str, comment: &Comment) {
    let version = page
        .review
        .with_untracked(|review| Some(review.as_ref()?.version));
    let onto = version.and_then(|version| layout::onto_change(comment, version));
    let (Some(number), Some(onto)) = (actions::number(comment), onto) else {
        return;
    };

    page.compose().moving.set(None);
    write(page, Call::post(client::move_url(id, number), &onto));
}

/// Withdraw the `draft` of comment `number` in review `id`, once the reader
/// confirms it.
fn withdraw(page: Page, id: &str, number: u32, draft: Drafted) {
    let question = match draft {
        Drafted::Comment => format!("Withdraw draft #{number}?"),
        Drafted::Reply => format!("Withdraw your draft reply to #{number}?"),
    };
    if !dom::confirm(&question) {
        return;
    }

    // The expected draft kind makes the server refuse the withdrawal if the
    // comment changed state in the meantime.
    write(page, Call::delete(client::withdraw_url(id, number, draft)));
}

/// Open the composer to apply `answer` to the listed proposal `numbers` with an
/// optional note on each.
///
/// Passing explicit comment numbers instead of targeting all pending proposals
/// prevents answering proposals added after the page last polled.
pub(super) fn settle(page: Page, answer: Answer, numbers: Vec<u32>) {
    if numbers.is_empty() {
        return;
    }

    page.compose().open(Draft::settle(numbers, answer));
}

/// Make `call`, polling at once when the server took it, and saying why when it
/// didn't.
fn write(page: Page, call: Call) {
    spawn_local(async move {
        let answer = client::send::<Value>(call).await;
        if page.gone() {
            return;
        }
        match answer {
            Ok(_) => {
                page.notice.set(None);
                page.compose().refreshed();
            }
            Err(error) => page.notice.set(Some(error)),
        }
    });
}

/// Whether the review is closed, and takes no changes until it is opened again.
pub(super) fn closed(page: Page) -> bool {
    page.review.with(|review| {
        review
            .as_ref()
            .is_some_and(|review| review.head.status == State::Closed)
    })
}

/// Mark what `mark` says in the file shown, and take the offer of it away.
pub(super) fn mark(page: Page, mark: Mark) {
    let compose = page.compose();
    let id = compose.id.get_value();
    let call = match mark {
        Mark::Approve(target) => {
            place(&target, None).map(|place| Call::post(client::approvals_url(&id), &place))
        }
        Mark::ReadTo(target) => place(&target, block_end(page, &target))
            .map(|place| Call::put(client::read_url(&id), &place)),
        Mark::Unapprove(number) => Some(Call::delete(client::approval_url(&id, number))),
        Mark::MoveTo(number, target) => {
            place(&target, None).map(|place| Call::post(client::move_url(&id, number), &place))
        }
    };

    compose.moving.set(None);
    compose.pending.set(None);
    capture::clear();
    if let Some(call) = call {
        write(page, call);
    }
}

/// The range `target` covers, as a request names it, or the place `end` in its
/// file when that is given; `None` for a target that is no range.
fn place(target: &Target, end: Option<usize>) -> Option<AnchorRequest> {
    let Target::Range {
        path,
        version,
        bytes,
        ..
    } = target
    else {
        return None;
    };

    Some(AnchorRequest {
        version: Some(*version),
        path: Some(path.clone()),
        range: None,
        bytes: Some(end.map_or(*bytes, |end| [end, end])),
    })
}

/// The byte of the file at which the block ends that the range `target` covers
/// ends in, as the file is drawn; `None` while it isn't.
fn block_end(page: Page, target: &Target) -> Option<usize> {
    let Target::Range { bytes, .. } = target else {
        return None;
    };
    let pane = page.pane.get_untracked()?;

    page.file.with_untracked(|file| {
        let source = &file.as_ref()?.as_ref().ok()?.source;
        seat::end(&seat::under(&pane, source, *bytes)?)
    })
}

/// Forget how far the file shown was read.
pub(super) fn forget_read(page: Page) {
    let Some(path) = page.shown.get_untracked() else {
        return;
    };
    let id = page.compose().id.get_value();

    write(page, Call::delete(client::unread_url(&id, &path)));
}

/// The top bar's controls: starting a delegated review and sending the comments
/// that wait to the assistant, or stopping the pass or delegated review this
/// server runs; and opening a closed review again.
///
/// While either runs, neither is started: the two hold the same lock.
pub(super) fn controls(page: Page) -> impl RenderHtml {
    move || {
        if !writable(page) {
            return closed(page).then(|| {
                widget::action(Tone::Plain, "Reopen", move || {
                    let id = page.compose().id.get_value();
                    write(page, Call::post_empty(client::reopen_url(&id)));
                })
                .into_any()
            });
        }
        let running = page
            .status
            .with(|status| status.as_ref().and_then(|status| status.running.clone()));

        Some(match running {
            None => (delegate(page), send(page)).into_any(),
            Some(running) if running.stoppable => widget::action(Tone::Plain, "Stop", move || {
                stop(page, &running);
            })
            .into_any(),
            Some(_) => ().into_any(),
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

/// Stop `running`; the server stops nothing when something else runs by then.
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

    write(page, Call::post(client::stop_url(&id), &request));
}

/// The button that starts a comment on no passage of the file, in a review that
/// takes changes.
///
/// A review of one file has one thing such a comment can be on, the review.
/// A review of several asks whether the file shown or the review is meant, by
/// setting `scoping`.
pub(super) fn add_comment(page: Page, scoping: RwSignal<bool>) -> Option<impl RenderHtml> {
    if !writable(page) {
        return None;
    }
    let several = page.review.with(|review| {
        review
            .as_ref()
            .is_some_and(|review| review.head.files.len() > 1)
    });

    Some(
        button()
            .attr("type", "button")
            .class(widget::small_button_class(Tone::Plain))
            .on(ev::click, move |_| {
                if several {
                    scoping.update(|asking| *asking = !*asking);
                } else {
                    page.compose().open(Draft::comment(Target::Review));
                }
            })
            .child("Add comment"),
    )
}

/// The question of what a new comment is on, the file shown or the review,
/// while `scoping` says [`add_comment`] asks it.
pub(super) fn scope(page: Page, scoping: RwSignal<bool>) -> Option<impl RenderHtml> {
    if !scoping.get() || !writable(page) {
        return None;
    }
    let path = page.shown.get()?;
    let version = page.review.with(|review| Some(review.as_ref()?.version))?;
    let name = path.rsplit('/').next().unwrap_or(&path).to_owned();

    // A file's name can be wider than the comments' column.
    let file = span().class("max-w-40 truncate").child(name);

    Some(
        div()
            .class("flex flex-wrap items-center gap-2 pb-2 text-sm text-muted")
            .child((
                "Comment on",
                widget::action(Tone::Plain, file, move || {
                    scoping.set(false);
                    page.compose().open(Draft::comment(Target::File {
                        path: path.clone(),
                        version,
                    }));
                }),
                widget::action(Tone::Plain, "the whole review", move || {
                    scoping.set(false);
                    page.compose().open(Draft::comment(Target::Review));
                }),
            )),
    )
}

/// The button of the notice that the files on disk changed, which records them
/// as a new version and shows it.
pub(super) fn record_button(page: Page) -> Option<impl RenderHtml> {
    writable(page).then(|| {
        widget::action(Tone::Plain, "Record a new version", move || {
            record(page);
        })
    })
}

fn record(page: Page) {
    let call = Call::post_empty(client::versions_url(&page.compose().id.get_value()));
    spawn_local(async move {
        let answer = client::send::<Recorded>(call).await;
        if page.gone() {
            return;
        }
        match answer {
            Ok(_) => {
                let view = page.view.get_untracked();
                page.nav.go(Route::Review(ReviewView {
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

/// Pick the comment numbered `number`, whose card was clicked: bring it out,
/// and scroll the file to its passage, leaving a changes view for the file
/// first.
fn pick(page: Page, number: u32) {
    page.reveal.set_value(Some(Reveal::Passage(number)));
    page.picked.set(Some(number));

    let view = page.view.get_untracked();
    if view.changes.is_some() {
        page.nav.go(Route::Review(ReviewView {
            changes: None,
            ..view
        }));
    }
}

/// Handle a click in the file pane: select the clicked comment passage, follow
/// a clicked link, or clear the selection.
///
/// A plain click on a link inside a comment's passage selects the comment so
/// its thread (inline on wide screens, or in a bottom sheet on narrow screens)
/// can offer the link.
/// If the thread cannot open, the click follows the link directly.
/// A modified click follows the link directly.
///
/// Clicking the already-selected passage cycles to the next overlapping
/// comment, and after the last one closes it ([`layout::next`]).
pub(super) fn tap(page: Page, event: &MouseEvent) {
    let target = event
        .target()
        .and_then(|target| target.dyn_into::<Element>().ok());
    let within = |selector: &str| {
        target
            .as_ref()
            .and_then(|target| target.closest(selector).ok().flatten())
    };
    // The composer sits in the file's text, and its clicks are its own.
    if within(&format!(".{PLAIN}")).is_some() {
        return;
    }
    let link = within(LINK);
    if let Some(link) = &link
        && (!dom::plain(event) || capture::selecting())
    {
        return follow(page, event, link);
    }
    // The click that ends a drag selected text, and picked nothing.
    if capture::selecting() {
        return;
    }

    tap_passages(page, event, link.as_ref());
}

/// Handle a plain click in the file pane against overlapping passages: cycle to
/// the next comment, deselect after the last one, or (when no passage was hit)
/// follow `link` or offer to remove an overlapping approval.
fn tap_passages(page: Page, event: &MouseEvent, link: Option<&Element>) {
    let (Some(pane), Some(file)) = (page.pane.get_untracked(), page.shown.get_untracked()) else {
        return;
    };
    let at = Point {
        x: f64::from(event.client_x()),
        y: f64::from(event.client_y()),
    };
    let hits = passages_at(page, &pane, &file, at);
    let next = layout::next(&hits, page.picked.get_untracked());

    // Clicking the passage after the last overlapping comment deselects it
    // without following any link or toggling an approval.
    if next.is_none() && !hits.is_empty() {
        if link.is_some() {
            event.prevent_default();
        }
        return page.picked.set(None);
    }
    // Follow the link directly if selecting this comment would not show its
    // thread (e.g. while replying to another comment).
    let number = next.filter(|number| link.is_none() || thread::would_show(page, *number));
    let Some(number) = number else {
        if let Some(link) = link {
            return follow(page, event, link);
        }
        page.picked.set(None);
        return point_at_approval(page, &pane, &file, at);
    };
    // Suppress default navigation; the inline thread provides a "Follow link" button.
    if link.is_some() {
        event.prevent_default();
    }
    pick_passage(page, number);
}

/// Select comment `number` after a click on its passage.
///
/// On narrow screens the thread opens in a bottom sheet that may cover the
/// lower part of the file, so scroll the passage into view.
fn pick_passage(page: Page, number: u32) {
    if offers_approval(page) {
        page.compose().pending.set(None);
    }
    if !dom::wide() {
        page.reveal.set_value(Some(Reveal::Passage(number)));
    }
    page.picked.set(Some(number));
}

/// Return `(comment_number, byte_range)` pairs for comment passages under `at`
/// in `pane`, respecting the current resolved-comments filter.
fn passages_at(page: Page, pane: &Element, file: &str, at: Point) -> Vec<(u32, [usize; 2])> {
    let resolved = page.view.with_untracked(|view| view.resolved);
    let passages = page.review.with_untracked(|review| {
        review.as_ref().map_or_default(|review| {
            with_shown_untracked(page, file, |file| {
                layout::passages(&review.comments, file, resolved)
            })
        })
    });

    page.file.with_untracked(|shown| {
        shown
            .as_ref()
            .and_then(|shown| shown.as_ref().ok())
            .map_or_default(|shown| capture::hit(pane, &shown.source, &passages, at))
    })
}

/// Offer to take back the approval of the passage of `file` drawn under `at` in
/// `pane`, in a review that takes changes; a click on no such passage takes
/// that offer away.
fn point_at_approval(page: Page, pane: &Element, file: &str, at: Point) {
    let compose = page.compose();
    let approved = page.review.with_untracked(|review| {
        review
            .as_ref()
            .map_or_default(|review| layout::approved(&review.approvals, file))
    });
    let hits = page.file.with_untracked(|shown| {
        shown
            .as_ref()
            .and_then(|shown| shown.as_ref().ok())
            .map_or_default(|shown| capture::hit(pane, &shown.source, &approved, at))
    });

    match layout::next(&hits, None).filter(|_| writable(page)) {
        Some(number) => {
            compose.anchor.set(Some(Anchor::Pointer {
                x: at.x,
                backward: false,
                selection: Rect {
                    left: at.x,
                    top: at.y - HALF_LINE,
                    right: at.x,
                    bottom: at.y + HALF_LINE,
                },
            }));
            compose.pending.set(Some(Pending::Approved(number)));
        }
        None if offers_approval(page) => compose.pending.set(None),
        None => {}
    }
}

/// Whether the reader is offered taking an approval back.
fn offers_approval(page: Page) -> bool {
    page.compose()
        .pending
        .with_untracked(|pending| matches!(pending, Some(Pending::Approved(_))))
}

/// Handle a click in the changes-view file pane by following any clicked link.
pub(super) fn tap_changed(page: Page, event: &MouseEvent) {
    let link = event
        .target()
        .and_then(|target| target.dyn_into::<Element>().ok())
        .and_then(|target| target.closest(LINK).ok().flatten());

    if let Some(link) = link {
        follow(page, event, &link);
    }
}

/// Handle a click on `link` in the file pane, delegating to [`open`].
///
/// Same-file heading anchors and modified clicks on external links are left to
/// the browser's default navigation.
fn follow(page: Page, event: &MouseEvent, link: &Element) {
    let Some(shown) = page.shown.get_untracked() else {
        return;
    };
    let href = link.get_attribute("href").unwrap_or_default();

    match link::resolve(&href, &shown) {
        // The browser scrolls to the heading the fragment names.
        link::Target::Heading(_) => {}
        // Let the browser handle modified clicks (new tab or window).
        link::Target::Elsewhere if !dom::plain(event) => {}
        _ => {
            event.prevent_default();
            open(page, &href);
        }
    }
}

/// Navigate to `href` relative to the currently shown file ([`link::resolve`]).
///
/// Scrolls to same-file headings, switches to other files tracked by the
/// review, and opens external URLs in a new tab.
/// Displays a notice when the target is outside the review's tracked files.
pub(super) fn open(page: Page, href: &str) {
    let Some(shown) = page.shown.get_untracked() else {
        return;
    };

    let (path, heading) = match link::resolve(href, &shown) {
        link::Target::Heading(anchor) => return dom::go_to_heading(&anchor),
        link::Target::Elsewhere => return dom::open(href),
        link::Target::Nowhere => {
            return page.notice.set(Some(format!(
                "The link to {href} leads out of this review's files."
            )));
        }
        link::Target::File { path, heading } => (path, heading),
    };

    let tracked = page.review.with_untracked(|review| {
        review
            .as_ref()
            .is_some_and(|review| review.head.files.contains(&path))
    });
    if !tracked {
        return page.notice.set(Some(format!(
            "{path} is not one of this review's files, which are all this page can show."
        )));
    }
    if path == shown {
        return dom::go_to_heading(heading.as_deref().unwrap_or_default());
    }

    show_file(page, path, heading);
}

/// Show the review's file `path` in place of the one shown, at the heading with
/// the anchor `heading`, or from its start.
pub(super) fn show_file(page: Page, path: String, heading: Option<String>) {
    let to = Route::Review(ReviewView {
        file: Some(path),
        ..page.view.get_untracked()
    });
    page.nav.go_to_heading(to, heading.as_deref());
    match heading {
        // Scrolled to once the file is drawn.
        Some(anchor) => page.reveal.set_value(Some(Reveal::Heading(anchor))),
        None => dom::show_top(),
    }
}

/// Scroll to the `#fragment` heading anchor on `popstate` (browser Back or
/// Forward) once the target file is rendered.
///
/// If the target file is already rendered in the pane, scrolls immediately;
/// otherwise schedules a reveal for when the file finishes rendering.
pub(super) fn follow_history(page: Page) {
    // Registered after `Nav`'s `popstate` listener, so `page.view` already
    // reflects the new route when this handler runs.
    let listening = window_event_listener_untyped("popstate", move |_| {
        let Some(anchor) = dom::heading_anchor().filter(|_| !page.gone()) else {
            return;
        };
        let drawn = page.file.with_untracked(|file| {
            let path = file.as_ref()?.as_ref().ok()?.path.clone();
            Some(path)
        });
        let pane = page.pane.get_untracked();
        match pane.filter(|_| drawn.is_some() && drawn == page.shown.get_untracked()) {
            Some(pane) => dom::show_heading(&pane, &anchor),
            None => page.reveal.set_value(Some(Reveal::Heading(anchor))),
        }
    });
    on_cleanup(move || listening.remove());
}

/// Take back, on Escape, the nearest thing the reader was offered or shown: the
/// actions for a selection, then the comment picked, then the composer, asking
/// first when something was written in it, then the comments' sheet.
pub(super) fn follow_keys(page: Page) {
    let listening = window_event_listener_untyped("keydown", move |event| {
        let escape = event
            .dyn_ref::<KeyboardEvent>()
            .is_some_and(|event| event.key() == "Escape");
        // The page may be gone by the time a key is pressed.
        let Some(compose) = page.compose.try_get_value().filter(|_| escape) else {
            return;
        };

        if compose.pending.with_untracked(Option::is_some) {
            compose.pending.set(None);
            capture::clear();
        } else if compose.moving.with_untracked(Option::is_some) {
            compose.moving.set(None);
        } else if page.picked.get_untracked().is_some() {
            page.picked.set(None);
        } else if !compose.dismiss() {
            page.panel.set(false);
        }
    });
    on_cleanup(move || listening.remove());
}

/// Handle a click outside the file pane (clicks inside the pane are handled by
/// [`tap`]): select the clicked comment card or deselect the current comment
/// according to [`layout::outside`].
///
/// Attached to the `<main>` container rather than `window` because iOS Safari
/// only synthesizes click events on elements with an ancestor click listener.
/// Reads `composed_path()` before selection changes re-render and detach the
/// clicked card element.
pub(super) fn click(page: Page, event: &MouseEvent) {
    if in_pane(page, event) {
        return;
    }
    let path = event.composed_path();
    let path = path
        .iter()
        .filter_map(|node| node.dyn_into::<Element>().ok())
        .map(|element| {
            let card = element
                .matches("article")
                .unwrap_or_default()
                .then(|| card::number_of(&element.id()))
                .flatten();
            (card, element.matches(KEEPS_PICK).unwrap_or_default())
        });

    match layout::outside(path) {
        Outside::Pick(number) => pick(page, number),
        Outside::Keep => {}
        // The click that ends a drag selected text, and puts nothing away.
        Outside::Drop if capture::selecting() || page.picked.get_untracked().is_none() => {}
        Outside::Drop => page.picked.set(None),
    }
}

/// Read the selection in the file once it is made, to offer a comment on it.
///
/// A selection dragged with a mouse is read when the mouse lets go, and offered
/// where it did.
/// Any other, made with a touch screen's handles or the keyboard, is read once
/// it stays as it is for [`SETTLE`].
///
/// No selection is read while the composer sits in the file's text, which
/// `site` says ([`layout::offers_selection`]).
pub(super) fn follow_selection(page: Page, site: Memo<Option<Site>>) {
    let waiting = Rc::new(Cell::new(None::<TimeoutHandle>));
    let dragging = Rc::new(Cell::new(false));
    // Where along the line a mouse last let go of a selection, and when.
    let released = Rc::new(Cell::new(None::<(f64, f64)>));

    let read = {
        let released = Rc::clone(&released);
        Rc::new(move |after: Duration| {
            if let Some(handle) = waiting.take() {
                handle.clear();
            }
            let released = Rc::clone(&released);
            waiting
                .set(set_timeout(move || take_selection(page, site, released.get()), after).ok());
        })
    };

    document_listener("pointerdown", {
        let dragging = Rc::clone(&dragging);
        move |event| dragging.set(mouse(&event) && in_pane(page, &event))
    });
    document_listener("pointerup", {
        let (dragging, read) = (Rc::clone(&dragging), Rc::clone(&read));
        move |event| {
            if !dragging.replace(false) {
                return;
            }
            if let Some(event) = event.dyn_ref::<MouseEvent>() {
                released.set(Some((f64::from(event.client_x()), dom::now())));
            }
            read(RELEASED);
        }
    });
    document_listener("pointercancel", {
        let dragging = Rc::clone(&dragging);
        move |_| dragging.set(false)
    });
    document_listener("selectionchange", move |_| {
        // A selection still being dragged is read when the mouse lets go.
        if !dragging.get() {
            read(SETTLE);
        }
    });
}

/// Whether a mouse, and not a finger or a pen, caused the pointer event
/// `event`.
fn mouse(event: &Event) -> bool {
    event
        .dyn_ref::<PointerEvent>()
        .is_some_and(|event| event.pointer_type() == "mouse")
}

/// Whether `event` happened in the file's text.
fn in_pane(page: Page, event: &Event) -> bool {
    let target = event
        .target()
        .and_then(|target| target.dyn_into::<Node>().ok());

    page.pane
        .get_untracked()
        .is_some_and(|pane| pane.contains(target.as_ref()))
}

/// Take the selection in the file as what a comment is offered for, in the file
/// view while the composer is not in the file's text, which `site` says.
///
/// `released` is where along the line, and when, a mouse last let go of a
/// selection in the file.
fn take_selection(page: Page, site: Memo<Option<Site>>, released: Option<(f64, f64)>) {
    // The page may be gone by the time the selection settles.
    let Some(compose) = page.compose.try_get_value() else {
        return;
    };
    let offered = site
        .try_get_untracked()
        .is_some_and(layout::offers_selection);
    if !offered || page.view.with_untracked(|view| view.changes.is_some()) {
        return;
    }
    let Some(element) = page.pane.get_untracked() else {
        return;
    };
    let Some(taken) = page.file.with_untracked(|file| {
        let file = file.as_ref()?.as_ref().ok()?;
        let captured = capture::read(&element, &file.source)?;

        Some(captured.map(|bytes| {
            Target::Range {
                path: file.path.clone(),
                version: file.version,
                bytes,
                excerpt: file
                    .source
                    .get(bytes[0]..bytes[1])
                    .unwrap_or_default()
                    .to_owned(),
            }
        }))
    }) else {
        // The reader deselected, unless the selection ended because they
        // pressed one of its actions. A click on an approved passage selects
        // nothing either, and what it offers stays.
        if !offers_approval(page) && !selection::kept(compose.pressed.get_value(), dom::now()) {
            compose.pending.set(None);
        }
        return;
    };
    let pending = match taken {
        Ok(target) => Pending::Captured(target),
        Err(refusal) => Pending::Refused(refusal),
    };

    // On a narrow screen the comments' sheet would lie over the actions, and
    // over the lower lines of what was selected.
    if !dom::wide() {
        page.panel.set(false);
    }
    compose.anchor.set(anchor(released));
    compose.pending.set(Some(pending));
}

/// What the actions for the selection just read are placed beside: the lines
/// selected, at the place along them where a mouse let go a moment ago, as
/// `released` says, or else the selection alone.
fn anchor(released: Option<(f64, f64)>) -> Option<Anchor> {
    let (selection, backward) = capture::shape()?;

    Some(
        match released.filter(|(_, when)| dom::now() - when < RELEASE_WINDOW) {
            Some((x, _)) => Anchor::Pointer {
                x,
                backward,
                selection,
            },
            None => Anchor::Selection(selection),
        },
    )
}

/// Drop the pending selection whenever the file's text is drawn again, which
/// takes the browser's selection with it.
pub(super) fn drop_selection(page: Page) {
    Effect::new(move |_| {
        page.file.track();
        page.compose().pending.set(None);
    });
}
