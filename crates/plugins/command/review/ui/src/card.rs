//! A comment's card: who wrote it, where it stands, what it is on, what it
//! says, the replies to it, and what the reviewer can do with it.
//!
//! A comment shows in two places: listed beside the file ([`card`]), and, once
//! picked, as its thread in the file's text, under its passage ([`thread`]).
//!
//! Bodies are the HTML the server rendered with `md-html`, which escapes raw
//! HTML in them.

use jp_review_api::{AnchorView, Comment, Reply, Role, Status, Verdict};
use reactive_graph::{prelude::*, signal::RwSignal};
use tachys::{
    html::{
        element::{a, article, blockquote, button, div, header, p, pre, span},
        event as ev,
    },
    prelude::*,
};
use web_sys::MouseEvent;

use crate::{
    actions::{self, Action},
    compose::INLINE,
    dom::{Nav, link, plain},
    layout,
    lines::Lines,
    route::{ReviewView, Route},
    text::{self, Line},
    widget::{self, Tone},
};

/// The classes of a diff: a suggestion's, or a file's.
pub(crate) const DIFF: &str = "my-2 overflow-x-auto rounded-md border border-line bg-canvas \
                               py-1.5 font-mono text-xs/5 wrap-anywhere whitespace-pre-wrap";

/// How much of a comment's body a folded card shows, in characters; the card
/// clamps it to two lines besides.
const OPENING_CHARS: usize = 200;

/// The classes of every listed card.
/// Scrolling a card into view keeps it clear of the heading that stays at the
/// top of the comments.
const CARD: &str = "scroll-mt-14 rounded-lg border border-l-4 border-line p-3 text-sm";

/// Action dispatcher and move state passed to comment cards while the review is
/// writable.
#[derive(Clone)]
pub(crate) struct Actor<A> {
    pub act: A,

    /// Comment number currently being moved; the next text selection offers to
    /// move this comment there.
    pub moving: RwSignal<Option<u32>>,

    /// Proposed replies whose parent thread cannot be moved, so their cards
    /// omit the Move button ([`actions::unmovable_replies`]).
    pub unmovable_replies: Vec<u32>,
}

impl<A> Actor<A> {
    /// Return whether `comment`'s card may offer the Move action.
    fn can_move(&self, comment: &Comment) -> bool {
        actions::number(comment).is_none_or(|number| !self.unmovable_replies.contains(&number))
    }
}

/// The id of the card of the comment numbered `number`.
///
/// The `:` keeps it apart from the ids of a file's headings, which the page
/// also holds: a heading's anchor has none.
pub(crate) fn id(number: u32) -> String {
    format!("comment:{number}")
}

/// Parse the comment number from a card element ID (`comment:{n}`).
#[must_use]
pub(crate) fn number_of(id: &str) -> Option<u32> {
    id.strip_prefix("comment:")?.parse().ok()
}

/// The classes of the edge that says where a comment stands.
fn edge(status: Status) -> &'static str {
    match status {
        // A draft's edge, faded: the reviewer hasn't answered it yet.
        Status::Proposed => "border-l-draft/40",
        Status::Draft => "border-l-draft",
        Status::Open => "border-l-accent",
        Status::Resolved | Status::Dismissed => "border-l-line opacity-75",
    }
}

/// The classes of the listed card of a comment that stands at `status`, brought
/// out when `picked`.
///
/// Only collapsed cards use a pointer cursor, since clicking opens them.
/// Selected cards expand the full thread so the reader can select text.
fn frame(status: Status, picked: bool) -> String {
    let edge = edge(status);
    if picked {
        return format!("{CARD} {edge} bg-accent/10 ring-2 ring-accent");
    }

    format!("{CARD} {edge} cursor-pointer bg-surface")
}

/// The classes of the mark saying where a comment stands.
fn status_mark(status: Status) -> &'static str {
    match status {
        Status::Proposed => {
            "rounded border border-dashed border-draft px-1.5 py-px text-xs font-medium text-ink"
        }
        Status::Draft => "rounded bg-draft px-1.5 py-px text-xs font-medium text-on-draft",
        Status::Open => "rounded bg-accent/10 px-1.5 py-px text-xs font-medium text-accent",
        Status::Resolved | Status::Dismissed => {
            "rounded bg-raised px-1.5 py-px text-xs font-medium text-muted"
        }
    }
}

/// CSS classes for the `question` badge on a comment card.
const QUESTION_MARK: &str = "rounded bg-raised px-1.5 py-px text-xs font-medium text-muted";

/// The classes of the mark saying what the assistant made of a comment.
fn verdict_mark(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Accept => "rounded bg-added/15 px-1.5 py-px text-xs font-medium text-added",
        Verdict::Decline => "rounded bg-removed/15 px-1.5 py-px text-xs font-medium text-removed",
        Verdict::Amend | Verdict::Defer | Verdict::Ask | Verdict::Answered | Verdict::Suggest => {
            "rounded bg-raised px-1.5 py-px text-xs font-medium text-muted"
        }
        // Left to the reviewer, which stands out as an open comment does.
        Verdict::Escalate => "rounded bg-accent/10 px-1.5 py-px text-xs font-medium text-accent",
    }
}

/// The card of `comment` among the comments listed beside the file, shown on
/// the page `here`.
///
/// Highlighted while `picked` matches this comment's number.
/// Clicks are handled at the page level using the card's element ID
/// ([`number_of`]).
/// When `act` is `Some`, renders action buttons for writable reviews.
pub(crate) fn card<A>(
    nav: Nav,
    comment: Comment,
    here: &ReviewView,
    act: Option<Actor<A>>,
    picked: RwSignal<Option<u32>>,
) -> impl RenderHtml + use<A>
where
    A: Fn(Action, &Comment) + Clone + Send + Sync + 'static,
{
    let number = actions::number(&comment);
    let status = comment.status;

    let is_picked = move || number.is_some() && picked.get() == number;

    article()
        .class(move || frame(status, is_picked()))
        .attr("id", number.map(id))
        .attr("aria-current", move || is_picked().then_some("true"))
        .child(contents(nav, comment, here, act, None, Some(picked)))
}

/// Render the inline thread for `comment` under its passage on `here`.
///
/// Passes comment actions to `act` when the review is writable, and invokes
/// `close` when the thread is dismissed.
/// Each entry in `links` pairs a link `href` from the comment's passage with a
/// callback that opens it.
pub(crate) fn thread<A, C, L>(
    nav: Nav,
    comment: Comment,
    here: &ReviewView,
    act: Option<Actor<A>>,
    close: C,
    links: Vec<(String, L)>,
) -> impl RenderHtml + use<A, C, L>
where
    A: Fn(Action, &Comment) + Clone + Send + Sync + 'static,
    C: Fn() + Send + Sync + 'static,
    L: Fn() + Send + Sync + 'static,
{
    let class = format!("{INLINE} border-l-4 {}", edge(comment.status));
    let close = button()
        .attr("type", "button")
        .class(widget::small_button_class(Tone::Quiet))
        .on(ev::click, move |_| close())
        .child("Close")
        .into_any();
    let links = (!links.is_empty()).then(|| {
        let rows = links
            .into_iter()
            .map(|(href, follow)| {
                // Include the href in the accessible name so screen readers
                // distinguish multiple link buttons.
                let follow = button()
                    .attr("type", "button")
                    .class(widget::small_button_class(Tone::Plain))
                    .attr("aria-label", format!("Follow link to {href}"))
                    .on(ev::click, move |_| follow())
                    .child("Follow link");

                div().class("flex items-center gap-2").child((
                    span()
                        .class("min-w-0 flex-1 truncate font-mono")
                        .attr("title", href.clone())
                        .child(href),
                    follow,
                ))
            })
            .collect::<Vec<_>>();

        div()
            .class("mb-2 grid gap-1 border-b border-line pb-2 text-xs text-muted")
            .child(rows)
    });

    article()
        .class(class)
        .attr("aria-label", "Comment")
        .child((links, contents(nav, comment, here, act, Some(close), None)))
}

/// What a comment's card holds.
///
/// `close` ends the heading of a thread in the file's text.
/// A thread sits right under the text its comment is on, so only a listed card
/// quotes that text.
/// A listed card, which `picked` is given for, is folded to its heading, the
/// opening of its body, and how many replies it holds until it is picked
/// ([`folded`]).
fn contents<A>(
    nav: Nav,
    comment: Comment,
    here: &ReviewView,
    act: Option<Actor<A>>,
    close: Option<AnyView>,
    picked: Option<RwSignal<Option<u32>>>,
) -> impl RenderHtml + use<A>
where
    A: Fn(Action, &Comment) + Clone + Send + Sync + 'static,
{
    let number = actions::number(&comment);
    let status = comment.status;
    let listed = close.is_none();
    let onto_change = act
        .as_ref()
        .filter(|actor| actor.can_move(&comment))
        .map(|actor| actor.act.clone());
    let buttons = act.map(|act| buttons(&comment, act));
    let proposed = comment.proposal.as_ref().map(|proposal| {
        p().class("mb-1.5 text-xs text-muted")
            .child(text::proposed(proposal, comment.reply_to))
    });
    let head = header()
        .class("mb-1.5 flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted")
        .child((
            span()
                .class("text-sm font-semibold text-ink")
                .child(comment.author.clone()),
            span().class(status_mark(status)).child(status.to_string()),
            comment
                .question
                .then(|| span().class(QUESTION_MARK).child("question")),
            number.map(|number| span().class("ml-auto").child(format!("#{number}"))),
            close,
        ));

    let here = here.clone();
    let shown = match picked {
        None => whole(nav, &comment, &here, listed, onto_change).into_any(),
        Some(picked) => (move || {
            if picked.get() == number {
                return whole(nav, &comment, &here, listed, onto_change.clone()).into_any();
            }
            folded(&comment).into_any()
        })
        .into_any(),
    };

    (head, proposed, shown, buttons)
}

/// Render the full body of `comment`, including outdated status, excerpt,
/// replies, recorded moves, and resolution timestamp.
///
/// `listed` is `true` for cards in the comments panel and `false` for inline
/// threads beneath a passage.
/// `act` dispatches card actions on writable reviews.
fn whole<A>(
    nav: Nav,
    comment: &Comment,
    here: &ReviewView,
    listed: bool,
    act: Option<A>,
) -> impl RenderHtml + use<A>
where
    A: Fn(Action, &Comment) + Clone + Send + Sync + 'static,
{
    let outdated = outdated(nav, comment, here, act);
    // A comment whose text changed shows that text in the diff of the change.
    let on = on(comment, listed && comment.anchor.replaced.is_none());
    let body = (!comment.body.is_empty())
        .then(|| div().class("jp-body").inner_html(comment.body_html.clone()));
    let resolved = comment.resolved_at.map(|at| {
        p().class("mt-2 text-xs text-muted")
            .child(format!("Resolved {}.", text::time(at)))
    });
    // Interleave recorded moves at the reply count where each move occurred.
    let moved_after = |after: usize| {
        comment
            .moves
            .iter()
            .filter(move |entry| entry.after == after)
            .map(|entry| {
                p().class("mt-2 text-xs text-muted")
                    .child(text::moved(entry))
                    .into_any()
            })
    };
    let mut replies = vec![];
    for (index, sent) in comment.replies.iter().enumerate() {
        replies.extend(moved_after(index));
        let change = change_link(nav, here, comment, sent);
        let reference = reference(nav, here, sent).or_else(|| reply_suggestion(nav, here, sent));
        replies.push(reply(sent.clone(), false, change, reference).into_any());
    }
    replies.extend(moved_after(comment.replies.len()));

    (
        outdated,
        on,
        body,
        replies,
        comment
            .draft_reply
            .clone()
            .map(|draft| reply(draft, true, None, None)),
        resolved,
    )
}

/// A listed card's `comment` while it isn't picked: the opening of its body,
/// two lines at most, and how many replies it holds, so several fit the column
/// at once.
fn folded(comment: &Comment) -> impl RenderHtml + use<> {
    let opening = if comment.body.trim().is_empty() {
        "Suggests a change.".to_owned()
    } else {
        text::opening(&comment.body, OPENING_CHARS)
    };
    let count = comment.replies.len() + usize::from(comment.draft_reply.is_some());

    (
        p().class("line-clamp-2 text-sm").child(opening),
        (count > 0).then(|| {
            p().class("mt-1 text-xs text-muted")
                .child(text::replies(count))
        }),
    )
}

/// Render action buttons for `comment`, dispatched through `actor`.
///
/// While `comment` (or its parent thread, via [`actions::move_target`]) is in
/// move mode, its Move button stays pressed and relabels to "Cancel move".
fn buttons<A>(comment: &Comment, actor: Actor<A>) -> impl RenderHtml + use<A>
where
    A: Fn(Action, &Comment) + Clone + Send + Sync + 'static,
{
    let offers_move = actor.can_move(comment);
    let Actor { act, moving, .. } = actor;
    let target = actions::move_target(comment);
    let buttons = actions::actions(comment)
        .into_iter()
        .filter(|action| *action != Action::Move || offers_move)
        .map(|action| {
            let (act, comment) = (act.clone(), comment.clone());
            let pressed =
                move || action == Action::Move && target.is_some() && moving.get() == target;
            button()
                .attr("type", "button")
                .class(move || {
                    widget::small_button_class(if pressed() {
                        Tone::Primary
                    } else {
                        Tone::Plain
                    })
                })
                .attr("aria-pressed", move || {
                    (action == Action::Move).then(|| pressed().to_string())
                })
                .on(ev::click, move |event: MouseEvent| {
                    // A click on a card picks its comment, which a press on
                    // one of its buttons doesn't ask for.
                    event.stop_propagation();
                    act(action, &comment);
                })
                .child(move || {
                    if pressed() {
                        "Cancel move"
                    } else {
                        action.label()
                    }
                })
        })
        .collect::<Vec<_>>();

    div().class("mt-2.5 flex flex-wrap gap-1.5").child(buttons)
}

/// Render the outdated notice for `comment`, linking to the latest version in
/// which its text resolved cleanly and showing the diff to the replacement text
/// when available; returns `None` when the anchor is not outdated.
///
/// Movable comments with replacement lines also include a button to move the
/// comment directly onto those lines via `act`.
fn outdated<A>(nav: Nav, comment: &Comment, here: &ReviewView, act: Option<A>) -> Option<AnyView>
where
    A: Fn(Action, &Comment) + Clone + Send + Sync + 'static,
{
    if !comment.anchor.outdated {
        return None;
    }

    let Some(last) = comment.anchor.resolved.as_ref() else {
        return Some(
            p().class("mb-1.5 text-xs text-muted")
                .child(format!(
                    "Written on version {}, and not in this one.",
                    comment.anchor.version
                ))
                .into_any(),
        );
    };
    let to = Route::Review(ReviewView {
        version: Some(last.version),
        changes: None,
        ..here.clone()
    });
    let seen = link(
        nav,
        to,
        widget::LINK,
        format!("last seen in version {}", last.version),
    );
    let when = comment
        .anchor
        .replaced
        .as_ref()
        .map_or_else(|| "The text changed since".to_owned(), text::changed);
    let change = layout::change(comment).map(|(was, became)| {
        pre()
            .class(format!("{DIFF} max-h-48 overflow-y-auto"))
            .attr("aria-label", "What the text became")
            .child(
                text::suggestion(was, became)
                    .into_iter()
                    .map(|(kind, line)| line_view(kind, line))
                    .collect::<Vec<_>>(),
            )
    });

    let onto = act.and_then(|act| onto_change(comment, act));

    Some(
        (
            p().class("mb-1.5 text-xs text-muted")
                .child((when, "; ", seen, ".", onto)),
            change,
        )
            .into_any(),
    )
}

/// Render the "Move onto the new text" button for an outdated movable comment
/// that has replacement lines.
fn onto_change<A>(comment: &Comment, act: A) -> Option<impl RenderHtml + use<A>>
where
    A: Fn(Action, &Comment) + Clone + Send + Sync + 'static,
{
    let replaced = comment
        .anchor
        .replaced
        .as_ref()
        .is_some_and(|replaced| replaced.range.is_some());
    if !replaced || !actions::actions(comment).contains(&Action::Move) {
        return None;
    }
    let comment = comment.clone();

    Some(
        button()
            .attr("type", "button")
            .class(format!("{} ml-1", widget::LINK))
            .on(ev::click, move |event: MouseEvent| {
                // A click on a card picks its comment, which this press doesn't
                // ask for.
                event.stop_propagation();
                act(Action::MoveOntoChange, &comment);
            })
            .child(Action::MoveOntoChange.label()),
    )
}

/// What `comment` is on: the diff a suggestion makes, or, when `quoted`, the
/// start of the text its range covers, which says which passage of the file a
/// listed card belongs to.
fn on(comment: &Comment, quoted: bool) -> Option<AnyView> {
    match (&comment.suggestion, &comment.excerpt) {
        (Some(replacement), excerpt) => {
            Some(suggestion(excerpt.as_deref().unwrap_or_default(), replacement).into_any())
        }
        (None, Some(excerpt)) if quoted && !excerpt.trim().is_empty() => Some(
            blockquote()
                .class("mb-1.5 line-clamp-2 border-l-2 border-line pl-2 text-xs text-muted")
                .child(excerpt.clone())
                .into_any(),
        ),
        (None, _) => None,
    }
}

/// Render a link to the passage where `sent` (a reply to `comment`) made its
/// change ([`site_link`]); returns `None` when the change is in `comment`'s own
/// file, which renders the change inline ([`layout::changed_elsewhere`]).
fn change_link(nav: Nav, here: &ReviewView, comment: &Comment, sent: &Reply) -> Option<AnyView> {
    let change = sent.change.as_ref()?;
    let path = layout::changed_elsewhere(comment, change)?;

    Some(
        p().class("mt-1 text-xs text-muted")
            .child(site_link(nav, here, path, &change.anchor, text::change_at))
            .into_any(),
    )
}

/// Render the passage referenced by `sent` as a [`site_link`] and quoted
/// excerpt, or `None` when the reply has no reference.
fn reference(nav: Nav, here: &ReviewView, sent: &Reply) -> Option<AnyView> {
    let site = sent.reference.as_ref()?;
    let path = site.anchor.path.as_deref()?;
    let quoted = site
        .excerpt
        .as_ref()
        .filter(|excerpt| !excerpt.trim().is_empty())
        .map(|excerpt| {
            blockquote()
                .class(
                    "mt-1 line-clamp-4 border-l-2 border-line pl-2 font-mono text-xs/5 \
                     whitespace-pre-wrap text-muted",
                )
                .child(excerpt.clone())
        });

    Some(
        div()
            .class("mt-1.5")
            .child((
                p().class("text-xs text-muted").child(site_link(
                    nav,
                    here,
                    path,
                    &site.anchor,
                    text::refers_to,
                )),
                quoted,
            ))
            .into_any(),
    )
}

/// Render the assistant suggestion attached to `sent`: a [`site_link`] to the
/// target passage, the diff preview, and its resolution status.
fn reply_suggestion(nav: Nav, here: &ReviewView, sent: &Reply) -> Option<AnyView> {
    let item = sent.suggestion.as_ref()?;
    let path = item.anchor.path.as_deref()?;

    Some(
        div()
            .class("mt-1.5")
            .child((
                p().class("text-xs text-muted").child(site_link(
                    nav,
                    here,
                    path,
                    &item.anchor,
                    text::suggested_for,
                )),
                suggestion(
                    item.excerpt.as_deref().unwrap_or_default(),
                    &item.replacement,
                ),
                p().class("text-xs text-muted").child(text::suggested(item)),
            ))
            .into_any(),
    )
}

/// Render a link to the anchored passage in `path`, formatting the link text
/// with `label`.
///
/// The URL points to the version resolved by [`site_route`] and includes the
/// passage's line range in the fragment (`#L3` or `#L3-L5`) so the review page
/// scrolls to and highlights those lines.
/// Whole-file anchors link to the file without a fragment.
fn site_link(
    nav: Nav,
    here: &ReviewView,
    path: &str,
    anchor: &AnchorView,
    label: fn(&str, Option<&str>) -> String,
) -> AnyView {
    let (to, range, lines) = site_route(here, path, anchor);
    let label = label(path, range);
    let Some(lines) = lines else {
        return link(nav, to, widget::LINK, label).into_any();
    };

    a().attr("href", lines.href(&to))
        .class(widget::LINK)
        .on(ev::click, move |event: MouseEvent| {
            // Let the browser handle modified clicks (new tab, new window, download).
            if !plain(&event) {
                return;
            }
            event.prevent_default();
            // Prevent the click from bubbling to the comment card handler, which
            // would select the card's comment and scroll to its passage instead of
            // the linked lines.
            event.stop_propagation();
            nav.go_to_lines(to.clone(), lines);
        })
        .child(label)
        .into_any()
}

/// Build the route to `path` at `anchor`'s projected version, along with its
/// displayed line range string and parsed [`Lines`].
fn site_route<'a>(
    here: &ReviewView,
    path: &str,
    anchor: &'a AnchorView,
) -> (Route, Option<&'a str>, Option<Lines>) {
    let placed = anchor.projected.as_ref();
    let range = placed
        .and_then(|placed| placed.range.as_deref())
        .or(anchor.range.as_deref());
    let to = Route::Review(ReviewView {
        file: Some(path.to_owned()),
        version: Some(placed.map_or(anchor.version, |placed| placed.version)),
        changes: None,
        ..here.clone()
    });

    (to, range, range.and_then(Lines::from_range))
}

/// Render a reply under a comment with its optional cross-file `change` link
/// and `reference` quote; `draft` marks an unsent reviewer reply.
fn reply(
    reply: Reply,
    draft: bool,
    change: Option<AnyView>,
    reference: Option<AnyView>,
) -> impl RenderHtml {
    let role = match reply.role {
        Role::Reviewer => "reviewer",
        Role::Assistant => "assistant",
    };

    div()
        .class("mt-2.5 border-t border-line pt-2.5")
        .attr("data-role", role)
        .child((
            div()
                .class("mb-1 flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted")
                .child((
                    span()
                        .class("text-sm font-semibold text-ink")
                        .child(reply.author),
                    reply.verdict.map(|verdict| {
                        span()
                            .class(verdict_mark(verdict))
                            .child(verdict.to_string())
                    }),
                    draft.then(|| span().class(status_mark(Status::Draft)).child("draft")),
                    reply
                        .proposal
                        .as_ref()
                        .map(|proposal| span().child(text::proposed(proposal, None))),
                )),
            div().class("jp-body").inner_html(reply.body_html),
            change,
            reference,
        ))
}

/// A suggestion as the diff it makes to the text its range covers.
fn suggestion(excerpt: &str, replacement: &str) -> impl RenderHtml {
    pre().class(DIFF).child(
        text::suggestion(excerpt, replacement)
            .into_iter()
            .map(|(kind, line)| line_view(kind, line))
            .collect::<Vec<_>>(),
    )
}

/// One line of a diff, styled as what it is.
pub(crate) fn line_view(kind: Line, line: String) -> impl RenderHtml {
    div().class(kind.class()).child(line)
}

#[cfg(test)]
#[path = "card_tests.rs"]
mod tests;
