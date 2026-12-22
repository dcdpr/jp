//! Which comments of a review show beside one of its files, in what order, and
//! what of the file's text they mark.
//!
//! The comments panel lists the comments on the review as a whole, on the whole
//! file, and on text removed since they were written first, in the order they
//! were written, and then the comments on a range of the file, in the order
//! their ranges start in it.
//! A comment on a range has that range highlighted in the file: its passage.
//! When the range's text changed since, its passage is where the assistant's
//! latest reply says it made the change, or else the lines the diff puts in the
//! text's place, highlighted apart ([`REPLACED`]).
//! A passage is text the page draws ([`Shown`]): a comment whose range covers
//! only source that renders to nothing, such as a code block's fence line, has
//! none, and is listed with the comments on the whole file.
//! Picking a card brings out its passage, and picking a passage its card; where
//! several comments are on the same text, picking it again brings out the next,
//! and picking it after the last puts the comment away ([`next`]).
//! Resolved comments are listed and highlighted only when asked for, and
//! comments on the review's other files show on their own pages.
//!
//! On a wide screen, what is about one passage opens in the file's text, right
//! under the passage ([`inline`]): the thread of the comment picked, and the
//! composer while it writes a comment on a range, an edit of one, or a reply.
//! Anything else the composer writes opens under the button that asked for it,
//! and a narrow screen keeps the composer in a sheet ([`site`]).
//!
//! The file's outline lists its headings, and marks the one being read
//! ([`reading`]).
//!
//! The passages the reviewer approved are highlighted too ([`approved`]), those
//! that changed since are listed with the comments ([`changed_since`]), and a
//! line across the text says how far the file was read ([`read_line`]).

use std::ops::RangeInclusive;

use jp_review_api::{AnchorRequest, Approval, Comment, Heading, ReadUntil, ReplySite, Status};

use crate::{
    actions,
    composer::{Kind, Target},
};

/// Highlight drawn over the text of pending proposals.
pub const PROPOSED: &str = "jp-proposed";

/// The underline drawn under the text of a proposal waiting for the reviewer's
/// answer, over whichever tint its text has: [`PROPOSED`]'s, or [`REPLACED`]'s
/// when the text changed since.
pub const UNANSWERED: &str = "jp-unanswered";

/// The highlight drawn over the text of draft comments.
pub const DRAFT: &str = "jp-draft";

/// The highlight drawn over the text of open comments.
pub const OPEN: &str = "jp-open";

/// The highlight drawn over the text of resolved comments, when they are shown.
pub const RESOLVED: &str = "jp-resolved";

/// The highlight drawn over the passages the reviewer approved.
pub const APPROVED: &str = "jp-approved";

/// The highlight drawn over the lines that took the place of a comment's text,
/// once that text changed.
pub const REPLACED: &str = "jp-replaced";

/// The highlight drawn over lines a changes view shows as changed.
pub const CHANGED: &str = "jp-changed";

/// The highlight drawn over the text being commented on: the selection the
/// reader is offered to comment on, or the range the composer writes about.
pub const PENDING: &str = "jp-pending";

/// The highlight drawn over the passage of the comment picked.
pub const FOCUS: &str = "jp-focus";

/// Every highlight the UI draws, a later one over an earlier one where two
/// cover the same text.
pub const HIGHLIGHTS: [&str; 10] = [
    RESOLVED, APPROVED, REPLACED, OPEN, PROPOSED, DRAFT, UNANSWERED, CHANGED, PENDING, FOCUS,
];

/// The file a page shows: its path, and the ranges of its source the page draws
/// text for, once the file is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown<'a> {
    pub path: &'a str,

    /// The source ranges with text drawn ([`crate::mapping::drawn`]); `None`
    /// while the file isn't drawn, when any range counts as drawn.
    pub drawn: Option<&'a [[usize; 2]]>,
}

impl Shown<'_> {
    /// Whether the page draws any text of the source `bytes`.
    #[must_use]
    pub fn draws(self, [start, end]: [usize; 2]) -> bool {
        self.drawn.is_none_or(|drawn| {
            drawn
                .iter()
                .any(|[from, until]| *from < end && start < *until)
        })
    }
}

/// A file whose text drawn isn't known.
impl<'a> From<&'a str> for Shown<'a> {
    fn from(path: &'a str) -> Self {
        Self { path, drawn: None }
    }
}

/// Whether `comment` shows on the page of `file`: it is on the review as a
/// whole, or on `file`.
fn on_page(comment: &Comment, file: &str) -> bool {
    comment
        .anchor
        .path
        .as_deref()
        .is_none_or(|path| path == file)
}

/// Return the byte range in `file` that `comment` targets in the displayed
/// version, falling back to its [`replacement`] when the original text changed;
/// returns `None` for comments on another file, without a range, whose text was
/// deleted, or whose range the page draws no text for.
#[must_use]
pub fn passage<'a>(comment: &Comment, file: impl Into<Shown<'a>>) -> Option<[usize; 2]> {
    let file = file.into();
    let anchor = &comment.anchor;
    if anchor.path.as_deref() != Some(file.path) || anchor.range.is_none() {
        return None;
    }

    anchor
        .projected
        .as_ref()
        .and_then(|projected| projected.bytes)
        .or_else(|| replacement(comment, file))
        .filter(|bytes| file.draws(*bytes))
}

/// Return the byte range in `file` standing in place of an outdated `comment`'s
/// text in the displayed version: the change anchor from the latest reply
/// ([`reply_change`]) when the page draws text of it, else the diff successor
/// lines; returns `None` if the comment is not outdated or its text was deleted
/// with no replacement.
#[must_use]
pub fn replacement<'a>(comment: &Comment, file: impl Into<Shown<'a>>) -> Option<[usize; 2]> {
    let file = file.into();
    let anchor = &comment.anchor;
    if !anchor.outdated {
        return None;
    }

    reply_change(comment, file.path)
        .map(|(bytes, _)| bytes)
        .filter(|bytes| file.draws(*bytes))
        .or_else(|| {
            let replaced = anchor.replaced.as_ref()?;
            replaced.range.is_some().then_some(replaced.bytes)
        })
}

/// The two sides of the change to an outdated `comment`'s text, for a diff: the
/// whole lines its version held, and the lines that replaced them in the
/// version shown, nothing for text removed; `None` when the comment isn't
/// outdated, or the server named no lines.
///
/// Both sides cover the same change, so lines the change rewrote next to the
/// comment's text show on both.
#[must_use]
pub fn change(comment: &Comment) -> Option<(&str, &str)> {
    let replaced = comment.anchor.replaced.as_ref()?;

    Some((
        replaced.was.as_deref()?,
        replaced.text.as_deref().unwrap_or_default(),
    ))
}

/// Where moving an outdated `comment` onto the lines that replaced its text
/// puts it: those lines, in `version`, the version the comment is placed in;
/// `None` when the comment isn't outdated, or its text was removed with nothing
/// in its place.
///
/// The lines are the new side of the diff the comment's card shows.
#[must_use]
pub fn onto_change(comment: &Comment, version: u32) -> Option<AnchorRequest> {
    let anchor = &comment.anchor;
    let replaced = anchor.replaced.as_ref().filter(|_| anchor.outdated)?;

    Some(AnchorRequest {
        version: Some(version),
        path: Some(anchor.path.clone()?),
        range: Some(replaced.range.clone()?),
        bytes: None,
    })
}

/// Return the projected byte range and excerpt in `file` from the latest reply
/// to `comment` that specifies a change anchor; returns `None` if no reply
/// specifies a change in `file` or that change anchor is itself outdated.
///
/// Only replies after the comment last moved count: a move puts the comment on
/// other text, and a change made before it is about text the comment has left.
#[must_use]
pub fn reply_change<'a>(comment: &'a Comment, file: &str) -> Option<([usize; 2], &'a str)> {
    let since = comment.moves.last().map_or(0, |found| found.after);

    comment
        .replies
        .get(since..)?
        .iter()
        .rev()
        .find_map(|reply| {
            let change = reply.change.as_ref()?;
            if change.anchor.path.as_deref() != Some(file) {
                return None;
            }
            let bytes = change.anchor.projected.as_ref()?.bytes?;

            Some((bytes, change.excerpt.as_deref().unwrap_or_default()))
        })
}

/// Return the file path of `change` when it differs from `comment`'s file so
/// the comment card can render a cross-file link; returns `None` when `change`
/// has no path or targets the same file as `comment`.
#[must_use]
pub fn changed_elsewhere<'a>(comment: &Comment, change: &'a ReplySite) -> Option<&'a str> {
    let path = change.anchor.path.as_deref()?;

    (comment.anchor.path.as_deref() != Some(path)).then_some(path)
}

/// Whether a comment at `status` is closed: resolved, or a proposal the
/// reviewer dismissed, which the page shows only when asked to.
fn closed(status: Status) -> bool {
    matches!(status, Status::Resolved | Status::Dismissed)
}

/// The comments the panel lists on the page of `file`, by their index in
/// `comments`, in the order it lists them; those closed only when `resolved`
/// says so.
#[must_use]
pub fn order<'a>(comments: &[Comment], file: impl Into<Shown<'a>>, resolved: bool) -> Vec<usize> {
    let file = file.into();
    let listed =
        |comment: &Comment| on_page(comment, file.path) && (resolved || !closed(comment.status));
    let mut general = vec![];
    let mut ranged = vec![];
    for (index, comment) in comments.iter().enumerate().filter(|(_, c)| listed(c)) {
        match passage(comment, file) {
            Some([start, _]) => ranged.push((start, index)),
            None => general.push(index),
        }
    }
    ranged.sort_unstable();

    general
        .into_iter()
        .chain(ranged.into_iter().map(|(_, index)| index))
        .collect()
}

/// How many closed comments, resolved or dismissed, the page of `file` lists
/// when asked to.
#[must_use]
pub fn resolved(comments: &[Comment], file: &str) -> usize {
    comments
        .iter()
        .filter(|comment| on_page(comment, file) && closed(comment.status))
        .count()
}

/// The passage of each comment highlighted in `file`, with the comment's
/// number; those closed only when `resolved` says so.
#[must_use]
pub fn passages<'a>(
    comments: &[Comment],
    file: impl Into<Shown<'a>>,
    resolved: bool,
) -> Vec<(u32, [usize; 2])> {
    let file = file.into();
    comments
        .iter()
        .filter(|comment| resolved || !closed(comment.status))
        .filter_map(|comment| Some((actions::number(comment)?, passage(comment, file)?)))
        .collect()
}

/// Of the passages a point of the file falls in, each with its comment's
/// number, the comment to bring out: the one with the shortest passage, which
/// is the inner one of two that nest, and the first of those as short.
///
/// When `picked` is one of them, it is the comment after `picked` instead, from
/// the shortest passage to the longest, so clicking the same text again brings
/// out each comment on it in turn; `None` after the longest, which puts the
/// comment picked away, and the next click starts from the shortest again.
#[must_use]
pub fn next(hits: &[(u32, [usize; 2])], picked: Option<u32>) -> Option<u32> {
    let mut order = hits.to_vec();
    // Stable, so passages as short stay in the order given.
    order.sort_by_key(|(_, [start, end])| end.saturating_sub(*start));

    let after = order
        .iter()
        .position(|(number, _)| Some(*number) == picked)
        .map_or(0, |index| index + 1);

    order.get(after).map(|(number, _)| *number)
}

/// The passage of each approval that stands in `file` as the version shown
/// holds it, with the approval's number.
#[must_use]
pub fn approved(approvals: &[Approval], file: &str) -> Vec<(u32, [usize; 2])> {
    approvals
        .iter()
        .filter(|approval| approval.anchor.path.as_deref() == Some(file))
        .filter_map(|approval| Some((approval.number, approval.anchor.projected.as_ref()?.bytes?)))
        .collect()
}

/// What a click outside the file's text does with the comment picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outside {
    /// Pick the comment with this number: the click was on its card.
    Pick(u32),

    /// Leave the comment picked: the click was on something that does what it
    /// does with a click, such as a field or a link.
    Keep,

    /// Put the comment picked away: the click was on nothing of the sort, such
    /// as the margin beside the file.
    Drop,
}

/// What a click outside the file's text does, `path` naming each element it
/// went through, from the one clicked out to the page: the number of the
/// comment whose card it is, and whether it does something with a click itself.
///
/// A click anywhere in a card picks its comment, the card's links included.
#[must_use]
pub fn outside(path: impl IntoIterator<Item = (Option<u32>, bool)>) -> Outside {
    let mut kept = false;
    for (card, keeps) in path {
        if let Some(number) = card {
            return Outside::Pick(number);
        }
        kept |= keeps;
    }

    if kept { Outside::Keep } else { Outside::Drop }
}

/// The approvals of passages of `file` that changed since they were approved:
/// those that don't stand in version `shown`, made in it or in an earlier one.
///
/// An approval made in a later version than the one shown is of text that
/// version doesn't hold yet.
#[must_use]
pub fn changed_since<'a>(approvals: &'a [Approval], file: &str, shown: u32) -> Vec<&'a Approval> {
    approvals
        .iter()
        .filter(|approval| approval.anchor.path.as_deref() == Some(file))
        .filter(|approval| approval.anchor.outdated && approval.anchor.version <= shown)
        .collect()
}

/// Projected read-until marker for a file in the displayed version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadLine {
    /// 1-based line number (e.g. `"42"`).
    pub line: String,

    /// Half-open UTF-8 byte range of the line, excluding its line ending.
    pub bytes: [usize; 2],
}

/// Return the projected read-until line for `file` in the displayed version, or
/// `None` if no marker is set or the marker does not project onto that version.
#[must_use]
pub fn read_line(read: &[ReadUntil], file: &str) -> Option<ReadLine> {
    let placed = read
        .iter()
        .find(|read| read.path == file)?
        .projected
        .as_ref()?;

    Some(ReadLine {
        line: placed.range.clone()?,
        bytes: placed.bytes?,
    })
}

/// What sits in the text of a file, right under a passage of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inline {
    /// The composer alone, under these bytes: writing a new comment on them, or
    /// an edit of the comment on them, which the fields it edits stand in for.
    Composer([usize; 2]),

    /// The thread of the comment numbered `number`, under its passage, and
    /// under the thread the composer, while it writes a reply to it.
    Thread {
        number: u32,
        bytes: [usize; 2],
        replying: bool,
    },
}

impl Inline {
    /// The bytes of the file it sits under.
    #[must_use]
    pub fn bytes(self) -> [usize; 2] {
        match self {
            Self::Composer(bytes) | Self::Thread { bytes, .. } => bytes,
        }
    }

    /// Whether the composer sits in the file's text.
    #[must_use]
    pub fn composing(self) -> bool {
        match self {
            Self::Composer(_) => true,
            Self::Thread { replying, .. } => replying,
        }
    }
}

/// What sits in the text of `file`, shown as version `shown`, where `comments`
/// are placed in version `placed`: what the composer writes, `draft`, when that
/// is about a passage of the file, or else the thread of the comment `picked`.
///
/// `None` when neither has a passage in the file as shown.
/// What is about no passage (the review, a whole file, text that changed since,
/// a pass) is written beside the file.
#[must_use]
pub fn inline<'a>(
    draft: Option<&Kind>,
    picked: Option<u32>,
    comments: &[Comment],
    file: impl Into<Shown<'a>>,
    [shown, placed]: [u32; 2],
) -> Option<Inline> {
    let file = file.into();
    let passage_of = |number: u32| {
        let comment = comments
            .iter()
            .find(|comment| actions::number(comment) == Some(number))?;

        passage(comment, file).filter(|_| shown == placed)
    };
    let thread = |number: u32, replying: bool| {
        Some(Inline::Thread {
            number,
            bytes: passage_of(number)?,
            replying,
        })
    };

    match draft {
        Some(Kind::Comment {
            on:
                Target::Range {
                    path,
                    version,
                    bytes,
                    ..
                },
        }) => (path == file.path && *version == shown).then_some(Inline::Composer(*bytes)),
        Some(Kind::Edit { number, .. }) => passage_of(*number).map(Inline::Composer),
        Some(Kind::Reply { number } | Kind::Answer { number, .. }) => thread(*number, true),
        Some(Kind::Comment { .. } | Kind::Settle { .. } | Kind::Pass | Kind::Delegate { .. })
        | None => thread(picked?, false),
    }
}

/// Where the composer is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Site {
    /// In the file's text, under the passage it writes about.
    File,

    /// Under the top bar's button that sends to the assistant.
    Send,

    /// At the top of the comments, under the button that adds one.
    Comments,

    /// In a sheet over the bottom of the screen, above the on-screen keyboard.
    Sheet,
}

/// Where the composer writing a draft of `kind` is drawn.
///
/// `in_file` says the draft is about a passage the file's text shows, which the
/// composer sits under ([`inline`]).
/// Otherwise a screen that isn't `wide` has it in a sheet, and a wide one under
/// the button that opened it: the one that sends a pass, or, for a comment on
/// no passage shown, the one that adds a comment.
#[must_use]
pub fn site(kind: &Kind, in_file: bool, wide: bool) -> Site {
    match kind {
        _ if in_file => Site::File,
        _ if !wide => Site::Sheet,
        Kind::Pass | Kind::Delegate { .. } => Site::Send,
        Kind::Comment { .. }
        | Kind::Edit { .. }
        | Kind::Reply { .. }
        | Kind::Answer { .. }
        | Kind::Settle { .. } => Site::Comments,
    }
}

/// Return `true` when selecting text in the file pane should offer the comment
/// popover, given the active composer `site` (`None` when the composer is
/// closed).
///
/// Only an inline composer in the file pane (`Some(Site::File)`) suppresses the
/// selection popover; composers open under **Send**, in the comments panel, or
/// in a bottom sheet leave the file text available for selection.
#[must_use]
pub fn offers_selection(site: Option<Site>) -> bool {
    site != Some(Site::File)
}

/// Heading levels (`h2` through `h4`) included in the file outline.
const OUTLINED: RangeInclusive<u8> = 2..=4;

/// The headings a file's outline lists, of `headings`.
#[must_use]
pub fn outline(headings: &[Heading]) -> Vec<&Heading> {
    headings
        .iter()
        .filter(|heading| OUTLINED.contains(&heading.level))
        .collect()
}

/// Return the unique link `href`s overlapping `passage`, in document order.
///
/// Each element of `spans` pairs a text span's enclosing link `href` (if any)
/// with its half-open byte range `[start, end]` in the source file.
#[must_use]
pub fn links_in(spans: &[(Option<&str>, [usize; 2])], passage: [usize; 2]) -> Vec<String> {
    let mut links: Vec<String> = vec![];
    for (link, [start, end]) in spans {
        let Some(link) = link.filter(|_| *start < passage[1] && passage[0] < *end) else {
            continue;
        };
        if !links.iter().any(|seen| seen == link) {
            links.push(link.to_owned());
        }
    }

    links
}

/// The heading being read, by its index in `tops`, the distance of each of the
/// outline's headings from the top of the window, in document order: the last
/// one at or above `line`, a distance from the top of the window too.
///
/// `None` above the first heading.
#[must_use]
pub fn reading(tops: &[f64], line: f64) -> Option<usize> {
    tops.iter().rposition(|top| *top <= line)
}

/// How far down to scroll the page for a passage spanning `passage` to show
/// inside `band`, both a top and a bottom measured from the top of the window:
/// nothing for a passage that shows there whole, and otherwise what puts the
/// passage's top at the band's.
#[must_use]
pub fn scroll_for([top, bottom]: [f64; 2], [from, until]: [f64; 2]) -> f64 {
    if top >= from && bottom <= until {
        return 0.0;
    }

    top - from
}

/// The ranges of `file` to highlight, and the highlight of each: every comment
/// on a range of it with a passage in the version shown, those resolved only
/// when `resolved` says so.
///
/// A passage that took the place of changed text is highlighted as
/// [`REPLACED`], whatever its comment's status; a proposal waiting for an
/// answer is underlined as [`UNANSWERED`] besides, whatever its tint.
#[must_use]
pub fn highlights<'a>(
    comments: &[Comment],
    file: impl Into<Shown<'a>>,
    resolved: bool,
) -> Vec<(&'static str, [usize; 2])> {
    let file = file.into();
    let mut wanted = vec![];
    for comment in comments {
        let Some(bytes) = passage(comment, file) else {
            continue;
        };
        let name = match comment.status {
            status if closed(status) && !resolved => continue,
            _ if replacement(comment, file).is_some() => REPLACED,
            Status::Proposed => PROPOSED,
            Status::Draft => DRAFT,
            Status::Open => OPEN,
            Status::Resolved | Status::Dismissed => RESOLVED,
        };
        wanted.push((name, bytes));
        if comment.status == Status::Proposed {
            wanted.push((UNANSWERED, bytes));
        }
    }

    wanted
}

/// The proposals listed on the page of `file`, by number, in the order the
/// comments are listed: what endorsing or dismissing them all acts on, so a
/// proposal the reader hasn't been shown is left as it is.
#[must_use]
pub fn proposals<'a>(comments: &[Comment], file: impl Into<Shown<'a>>) -> Vec<u32> {
    order(comments, file, false)
        .into_iter()
        .map(|index| &comments[index])
        .filter(|comment| comment.status == Status::Proposed)
        .filter_map(actions::number)
        .collect()
}

/// How many comments on `file` are not closed, for where the file is picked.
#[must_use]
pub fn unresolved(comments: &[Comment], file: &str) -> usize {
    comments
        .iter()
        .filter(|comment| comment.anchor.path.as_deref() == Some(file))
        .filter(|comment| !closed(comment.status))
        .count()
}

#[cfg(test)]
#[path = "layout_tests.rs"]
mod tests;
