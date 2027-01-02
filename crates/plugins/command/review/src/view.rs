//! What the commands show of a review: the records `jp -F json` prints and the
//! HTTP API answers with, which `render` lays out as text for a terminal.
//!
//! The records are `jp_review_api`'s types, built here from the review as
//! `review.json` holds it.
//! [`detail`] and [`comment`] place each comment's anchor in the version being
//! shown, the way `text::LineMap` carries a range from one version to another,
//! or mark it outdated there, with what took its text's place, and render each
//! comment's and reply's body as HTML.
//! [`approval`] places an approved passage the same way, and [`read_until`] the
//! last line read of a file.
//!
//! File lookups follow renames via [`Review::path_in`].
//! Anchors created on a comparison base version project onto the base version
//! that the displayed version compares against ([`target_version`]).

use std::collections::{BTreeSet, HashMap};

use jp_review_api as wire;
use serde::Serialize;

use crate::{
    anchor::{Anchor, Target},
    delegation::{Delegation, Proposal},
    id::{CommentRef, ReviewId},
    model::{Comment, FileEntry, Reply, Review, Role, Status, Version},
    moves::Move,
    pass::{Ended, Pass},
    progress::{Approval, ReadUntil},
    suggestion::Suggestion,
    text::{self, LineMap, Range, Successor, Text, hunks},
};

/// File contents, by the name of the blob holding them.
pub(crate) type Texts = HashMap<String, String>;

/// What every record of a review opens with.
fn head(id: ReviewId, review: &Review) -> wire::Head {
    wire::Head {
        id: id.to_string(),
        title: review.title.clone(),
        status: review.state(),
        author: review.author.clone(),
        created_at: review.created_at,
        closed_at: review.closed_at,
        files: review
            .latest_files()
            .into_iter()
            .map(ToOwned::to_owned)
            .collect(),
        comparison: review.comparison.clone(),
    }
}

/// The review `id`, as a listing shows it.
pub(crate) fn summary(id: ReviewId, review: &Review) -> wire::Summary {
    let mut comments = wire::Counts::default();
    for comment in &review.comments {
        match comment.status() {
            Status::Proposed => comments.proposed += 1,
            Status::Draft => comments.draft += 1,
            Status::Open => comments.open += 1,
            Status::Resolved => comments.resolved += 1,
            Status::Dismissed => comments.dismissed += 1,
        }
    }

    wire::Summary {
        head: head(id, review),
        latest: review.latest().map_or(0, |latest| latest.number),
        base: review.base(),
        comments,
        running: review.passes.running().map(|pass| pass.number),
    }
}

/// `review`, with its comments placed in version `shown`.
///
/// `texts` holds every blob [`blobs_needed`] names.
pub(crate) fn detail(id: ReviewId, review: &Review, shown: u32, texts: &Texts) -> wire::Detail {
    wire::Detail {
        head: head(id, review),
        revision: review.revision,
        version: shown,
        versions: review.versions.iter().map(version).collect(),
        renames: review.renames.clone(),
        conversation: review.passes.conversation.clone(),
        passes: review.passes.list.iter().map(pass).collect(),
        delegations: review.delegations.list.iter().map(delegation).collect(),
        automations: review.automations.list.clone(),
        comments: review
            .comments
            .iter()
            .map(|found| comment(id, review, found, shown, texts))
            .collect(),
        approvals: review
            .progress
            .approvals
            .iter()
            .map(|found| approval(review, found, shown, texts))
            .collect(),
        read_until: review
            .progress
            .read_until
            .iter()
            .map(|(path, found)| read_until(review, path, found, shown, texts))
            .collect(),
    }
}

fn version(version: &Version) -> wire::Version {
    wire::Version {
        number: version.number,
        label: version.label.clone(),
        created_at: version.created_at,
        base: version.base,
        files: version.files.clone(),
    }
}

pub(crate) fn pass(pass: &Pass) -> wire::Pass {
    wire::Pass {
        number: pass.number,
        author: pass.author.clone(),
        created_at: pass.created_at,
        version: pass.version,
        comments: pass.comments.clone(),
        message: pass.message.clone(),
        conversation: pass.conversation.clone(),
        ended: pass.ended.as_ref().map(ended),
    }
}

pub(crate) fn delegation(delegation: &Delegation) -> wire::Delegation {
    wire::Delegation {
        number: delegation.number,
        profile: delegation.profile.clone(),
        author: delegation.author.clone(),
        created_at: delegation.created_at,
        version: delegation.version,
        message: delegation.message.clone(),
        conversation: delegation.conversation.clone(),
        ended: delegation.ended.as_ref().map(ended),
    }
}

fn ended(ended: &Ended) -> wire::Ended {
    wire::Ended {
        outcome: ended.outcome,
        at: ended.at,
        version: ended.version,
        error: ended.error.clone(),
        answer: ended.answer.clone(),
    }
}

/// `found`, a comment on `review`, with its anchor placed in version `shown`.
///
/// `texts` holds every blob [`blobs_of`] names for the comment.
pub(crate) fn comment(
    id: ReviewId,
    review: &Review,
    found: &Comment,
    shown: u32,
    texts: &Texts,
) -> wire::Comment {
    let content = &found.content;
    // Only open comments can have a pending suggestion, because answering a
    // suggestion resolves the comment.
    let pending = found
        .pending_suggestion()
        .filter(|_| found.status() == Status::Open)
        .map(|(index, _)| index);

    wire::Comment {
        id: CommentRef {
            review: id,
            number: found.number,
        }
        .to_string(),
        status: found.status(),
        role: found.role,
        author: found.author.clone(),
        created_at: found.created_at,
        anchor: anchor_view(review, &content.anchor, shown, texts),
        excerpt: excerpt(review, &content.anchor, texts).map(ToOwned::to_owned),
        body: content.body.clone(),
        body_html: html(&content.body),
        suggestion: content.suggestion.clone(),
        question: content.question,
        replies: found
            .replies
            .iter()
            .enumerate()
            .map(|(index, sent)| wire::Reply {
                suggestion: sent.suggestion.as_ref().map(|made| {
                    suggestion_view(review, made, pending == Some(index), shown, texts)
                }),
                ..reply(review, sent, shown, texts)
            })
            .collect(),
        moves: found.moves.iter().filter_map(move_view).collect(),
        draft_reply: found
            .draft_reply
            .as_ref()
            .map(|draft| reply(review, draft, shown, texts)),
        resolved_at: found.resolved_at,
        proposal: found
            .proposal
            .as_ref()
            .map(|proposal| proposal_view(review, proposal)),
        reply_to: found.reply_to,
    }
}

/// Project a stored [`Move`] into its API response type.
pub(crate) fn move_view(entry: &Move) -> Option<wire::Move> {
    let Target::Range(path, range) = &entry.from.target else {
        return None;
    };

    Some(wire::Move {
        path: path.clone(),
        range: range.to_string(),
        version: entry.from.version,
        role: entry.role,
        author: entry.author.clone(),
        created_at: entry.created_at,
        after: entry.after,
    })
}

/// Where a proposal came from, as the API names its profile.
fn proposal_view(review: &Review, proposal: &Proposal) -> wire::Proposal {
    wire::Proposal {
        delegation: proposal.delegation,
        profile: review.proposed_by(proposal).unwrap_or_default().to_owned(),
        endorsed_at: proposal.endorsed_at,
        referred_at: proposal.referred_at,
        dismissed_at: proposal.dismissed_at,
        shared: proposal.shared,
        edit: proposal.edit,
        automation: proposal.automation,
    }
}

/// `anchor` as written, and where it falls in version `shown`.
fn anchor_view(review: &Review, anchor: &Anchor, shown: u32, texts: &Texts) -> wire::AnchorView {
    let projected = place(review, anchor, shown, texts);
    let resolved = projected
        .is_none()
        .then(|| last_resolved(review, anchor, shown, texts))
        .flatten();
    let replaced = resolved
        .as_ref()
        .and_then(|stood| replaced(review, anchor, stood.version, shown, texts));
    let (path, range) = match &anchor.target {
        Target::Review => (None, None),
        Target::File(path) => (Some(path.clone()), None),
        Target::Range(path, range) => (Some(path.clone()), Some(range.to_string())),
    };

    wire::AnchorView {
        version: anchor.version,
        path,
        range,
        outdated: projected.is_none(),
        projected,
        resolved,
        replaced,
    }
}

/// Build [`wire::Replaced`] for an outdated range `anchor` in version `shown`,
/// given the last version `stood` in which `anchor` resolved cleanly.
///
/// Returns `None` if `anchor` is not a range anchor or its file is absent from
/// `shown`.
/// Diffs the anchor's original version directly against `shown` so intermediate
/// versions do not affect the successor lines.
fn replaced(
    review: &Review,
    anchor: &Anchor,
    stood: u32,
    shown: u32,
    texts: &Texts,
) -> Option<wire::Replaced> {
    let Target::Range(path, range) = &anchor.target else {
        return None;
    };
    let target = target_version(review, anchor.version, shown);
    let old = Text::new(text_at(review, anchor.version, path, texts)?);
    let new = Text::new(resolved_text(review, anchor.version, path, target, texts)?.1);
    let version = versions_between(review, anchor.version, target)
        .into_iter()
        .find(|number| *number > stood)?;

    let map = LineMap::new(&old, &new);
    let was = old.excerpt(map.predecessor(*range)).map(ToOwned::to_owned);
    let (range, bytes, text) = match map.successor(*range) {
        Successor::Lines(lines) => {
            let bytes = new.bytes(lines)?;
            let text = new.excerpt(lines).map(ToOwned::to_owned);
            (Some(lines.to_string()), [bytes.start, bytes.end], text)
        }
        Successor::Removed { before } => {
            let at = new.line_start(before);
            (None, [at, at], None)
        }
    };

    Some(wire::Replaced {
        version,
        pass: pass_for_version(review, version),
        range,
        bytes,
        text,
        was,
    })
}

/// Return the pass number whose turn recorded `version`: a pass submitted
/// against an earlier version that either ended at or after `version` or is
/// still running.
///
/// Returns `None` for versions recorded outside a pass turn (such as edits
/// snapshotted before a pass starts).
fn pass_for_version(review: &Review, version: u32) -> Option<u32> {
    review
        .passes
        .list
        .iter()
        .find(|pass| {
            pass.version < version
                && match &pass.ended {
                    None => true,
                    Some(ended) => ended.version.is_some_and(|end| version <= end),
                }
        })
        .map(|pass| pass.number)
}

/// `found`, an approval in `review`, with its passage placed in version
/// `shown`.
///
/// `texts` holds every blob [`blobs_needed`] names.
pub(crate) fn approval(
    review: &Review,
    found: &Approval,
    shown: u32,
    texts: &Texts,
) -> wire::Approval {
    wire::Approval {
        number: found.number,
        author: found.author.clone(),
        created_at: found.created_at,
        anchor: anchor_view(review, &found.anchor, shown, texts),
        excerpt: excerpt(review, &found.anchor, texts).map(ToOwned::to_owned),
    }
}

/// How far `path` was read, as `found` says, with the last line read placed in
/// version `shown`.
///
/// `texts` holds every blob [`blobs_needed`] names.
pub(crate) fn read_until(
    review: &Review,
    path: &str,
    found: &ReadUntil,
    shown: u32,
    texts: &Texts,
) -> wire::ReadUntil {
    wire::ReadUntil {
        path: path.to_owned(),
        author: found.author.clone(),
        created_at: found.created_at,
        version: found.version,
        line: found.line,
        projected: read_line(review, path, found, shown, texts),
    }
}

/// The last line of `path` read, as version `shown` holds the file; `None` when
/// the file is absent from a version, or none of the lines read are left.
fn read_line(
    review: &Review,
    path: &str,
    found: &ReadUntil,
    shown: u32,
    texts: &Texts,
) -> Option<wire::Placed> {
    let old = Text::new(text_at(review, found.version, path, texts)?);
    let (resolved_path, new) = resolved_text(review, found.version, path, shown, texts)?;
    let new = Text::new(new);
    let line = LineMap::new(&old, &new).through(found.line);
    let bytes = new.bytes(Range::Lines {
        first: line,
        last: line,
    })?;

    Some(wire::Placed {
        version: shown,
        path: Some(resolved_path).filter(|resolved| resolved != path),
        range: Some(line.to_string()),
        bytes: Some([bytes.start, bytes.end]),
    })
}

/// Convert `suggestion` into a [`wire::Suggestion`], projecting its anchor onto
/// version `shown`.
fn suggestion_view(
    review: &Review,
    suggestion: &Suggestion,
    pending: bool,
    shown: u32,
    texts: &Texts,
) -> wire::Suggestion {
    wire::Suggestion {
        anchor: anchor_view(review, &suggestion.anchor, shown, texts),
        excerpt: excerpt(review, &suggestion.anchor, texts).map(ToOwned::to_owned),
        replacement: suggestion.replacement.clone(),
        applied_at: suggestion.applied_at,
        rejected_at: suggestion.rejected_at,
        pending,
    }
}

/// Convert `found` into a [`wire::Reply`], projecting its change and reference
/// anchors onto version `shown`.
///
/// Leaves `suggestion` unset; [`comment`] populates it via [`suggestion_view`]
/// once it determines whether the suggestion is pending.
fn reply(review: &Review, found: &Reply, shown: u32, texts: &Texts) -> wire::Reply {
    let site = |anchor: &Anchor| wire::ReplySite {
        anchor: anchor_view(review, anchor, shown, texts),
        excerpt: excerpt(review, anchor, texts).map(ToOwned::to_owned),
    };

    wire::Reply {
        role: found.role,
        author: found.author.clone(),
        created_at: found.created_at,
        body: found.body.clone(),
        body_html: html(&found.body),
        verdict: found.verdict,
        pass: found.pass,
        change: found.change.as_ref().map(site),
        reference: found.reference.as_ref().map(site),
        proposal: found
            .proposed
            .as_ref()
            .map(|proposed| proposal_view(review, &proposed.proposal)),
        suggestion: None,
    }
}

/// `markdown` rendered as HTML, raw HTML in it escaped.
fn html(markdown: &str) -> String {
    md_html::render(markdown).html
}

/// The blobs [`detail`] reads to place the comments of `review`, and what its
/// reviewer approved and read, in version `shown`.
pub(crate) fn blobs_needed(review: &Review, shown: u32) -> BTreeSet<&str> {
    review
        .comments
        .iter()
        .flat_map(|found| blobs_of(review, found, shown))
        .chain(progress_blobs(review, shown))
        .collect()
}

/// Return the blob hashes required by [`comment`] to project `found` and its
/// replies' change, reference, and suggestion anchors onto version `shown`.
pub(crate) fn blobs_of<'a>(review: &'a Review, found: &Comment, shown: u32) -> Vec<&'a str> {
    let changes = found
        .replies
        .iter()
        .flat_map(|reply| {
            let suggested = reply.suggestion.as_ref().map(|made| &made.anchor);
            reply.change.iter().chain(&reply.reference).chain(suggested)
        })
        .flat_map(|anchor| anchor_blobs(review, anchor, shown));

    anchor_blobs(review, &found.content.anchor, shown)
        .into_iter()
        .chain(changes)
        .collect()
}

/// The blobs [`approval`] and [`read_until`] read to place what the reviewer of
/// `review` approved and read in version `shown`.
pub(crate) fn progress_blobs(review: &Review, shown: u32) -> Vec<&str> {
    let progress = &review.progress;
    let approved = progress
        .approvals
        .iter()
        .flat_map(|found| anchor_blobs(review, &found.anchor, shown));
    let read = progress.read_until.iter().flat_map(|(path, found)| {
        let resolved = review.path_in(found.version, path, shown);
        let placed = resolved.and_then(|resolved| review.blob(shown, &resolved));

        review.blob(found.version, path).into_iter().chain(placed)
    });

    approved.chain(read).collect()
}

/// Return the version in which an anchor created on `written` should be placed
/// when displaying `shown`.
///
/// Returns `shown` unless `written` is a comparison base version and `shown` is
/// a working-tree version, in which case returns the base version that `shown`
/// compares against so base comments project across base updates.
fn target_version(review: &Review, written: u32, shown: u32) -> u32 {
    if !review.is_base(written) || review.is_base(shown) {
        return shown;
    }

    review
        .version(shown)
        .and_then(|version| version.base)
        .unwrap_or(shown)
}

/// Return version numbers between `written` and `target` in recording order,
/// including `written` and every version on the same side (working-tree or
/// base) as `target`.
fn versions_between(review: &Review, written: u32, target: u32) -> Vec<u32> {
    let side = review.is_base(target);
    let (low, high) = (written.min(target), written.max(target));

    review
        .versions
        .iter()
        .map(|version| version.number)
        .filter(|number| (low..=high).contains(number))
        .filter(|number| *number == written || review.is_base(*number) == side)
        .collect()
}

/// Resolve the path and text in `number` for the file at `path` in `written`.
fn resolved_text<'a>(
    review: &Review,
    written: u32,
    path: &str,
    number: u32,
    texts: &'a Texts,
) -> Option<(String, &'a str)> {
    let resolved = review.path_in(written, path, number)?;
    let text = text_at(review, number, &resolved, texts)?;

    Some((resolved, text))
}

/// Return blob hashes needed to project `anchor` to `shown`, covering every
/// version along [`versions_between`].
fn anchor_blobs<'a>(review: &'a Review, anchor: &Anchor, shown: u32) -> Vec<&'a str> {
    let Target::Range(path, _) = &anchor.target else {
        return vec![];
    };
    let target = target_version(review, anchor.version, shown);

    versions_between(review, anchor.version, target)
        .into_iter()
        .filter_map(|version| {
            let resolved = review.path_in(anchor.version, path, version)?;
            review.blob(version, &resolved)
        })
        .collect()
}

/// Return the latest placement of `anchor` strictly before its target version
/// for `shown`, or `None` if the target version precedes `anchor.version`.
fn last_resolved(
    review: &Review,
    anchor: &Anchor,
    shown: u32,
    texts: &Texts,
) -> Option<wire::Placed> {
    let target = target_version(review, anchor.version, shown);

    versions_between(review, anchor.version, target)
        .into_iter()
        .rev()
        .filter(|version| (anchor.version..target).contains(version))
        .find_map(|version| place_at(review, anchor, version, texts))
}

/// Project `anchor` onto the target version for `shown`, or return `None` if
/// the file is absent or the anchored lines changed.
fn place(review: &Review, anchor: &Anchor, shown: u32, texts: &Texts) -> Option<wire::Placed> {
    place_at(
        review,
        anchor,
        target_version(review, anchor.version, shown),
        texts,
    )
}

/// Project `anchor` into `version`, following renames.
fn place_at(review: &Review, anchor: &Anchor, version: u32, texts: &Texts) -> Option<wire::Placed> {
    let (written, range, bytes) = match &anchor.target {
        Target::Review => {
            return Some(wire::Placed {
                version,
                path: None,
                range: None,
                bytes: None,
            });
        }
        Target::File(path) => {
            let resolved = review.path_in(anchor.version, path, version)?;
            review
                .entry(version, &resolved)
                .filter(|entry| entry.exists())?;
            ((path, resolved), None, None)
        }
        Target::Range(path, range) => {
            let old = Text::new(text_at(review, anchor.version, path, texts)?);
            let (resolved, new) = resolved_text(review, anchor.version, path, version, texts)?;
            let new = Text::new(new);
            let projected = LineMap::new(&old, &new).project(*range)?;
            let bytes = new.bytes(projected)?;
            (
                (path, resolved),
                Some(projected.to_string()),
                Some([bytes.start, bytes.end]),
            )
        }
    };
    let (path, resolved) = written;

    Some(wire::Placed {
        version,
        path: Some(resolved).filter(|resolved| resolved != path),
        range,
        bytes,
    })
}

/// The text `anchor` covers, as the version it was written against holds it.
fn excerpt<'a>(review: &Review, anchor: &Anchor, texts: &'a Texts) -> Option<&'a str> {
    let Target::Range(path, range) = &anchor.target else {
        return None;
    };

    Text::new(text_at(review, anchor.version, path, texts)?).excerpt(*range)
}

/// What `path` holds in `version`, when it is there and `texts` has it.
pub(crate) fn text_at<'a>(
    review: &Review,
    version: u32,
    path: &str,
    texts: &'a Texts,
) -> Option<&'a str> {
    texts.get(review.blob(version, path)?).map(String::as_str)
}

/// How a pass went, as `jp -F json review submit` prints it.
#[derive(Debug, Serialize)]
pub(crate) struct PassReport<'a> {
    pub review: ReviewId,

    #[serde(flatten)]
    pub pass: &'a Pass,

    /// The replies the assistant wrote during the pass.
    pub replies: Vec<Answer<'a>>,

    /// The comments the assistant opened during the pass.
    pub opened: Vec<CommentRef>,

    /// The comments the pass sent that still wait on the assistant.
    pub unanswered: Vec<CommentRef>,

    /// Files that changed between the pass start version and end version, using
    /// their path in the end version (or start version if deleted).
    pub changed: Vec<String>,
}

/// A reply the assistant wrote, and the comment it answers.
#[derive(Debug, Serialize)]
pub(crate) struct Answer<'a> {
    pub comment: CommentRef,

    #[serde(flatten)]
    pub reply: &'a Reply,
}

/// How pass `number` of `review` went; `None` when there is no such pass.
pub(crate) fn pass_report(id: ReviewId, review: &Review, number: u32) -> Option<PassReport<'_>> {
    let pass = review.passes.get(number)?;
    let named = |number| CommentRef { review: id, number };
    let during =
        |role: Role, written: Option<u32>| role == Role::Assistant && written == Some(number);

    let replies = review
        .comments
        .iter()
        .flat_map(|comment| {
            comment
                .replies
                .iter()
                .filter(|reply| during(reply.role, reply.pass))
                .map(move |reply| Answer {
                    comment: named(comment.number),
                    reply,
                })
        })
        .collect();
    let opened = review
        .comments
        .iter()
        .filter(|comment| during(comment.role, comment.pass))
        .map(|comment| named(comment.number))
        .collect();
    let unanswered = pass
        .comments
        .iter()
        .filter(|sent| review.comment(**sent).is_ok_and(Comment::awaits_assistant))
        .map(|sent| named(*sent))
        .collect();
    let end = pass
        .ended
        .as_ref()
        .and_then(|ended| ended.version)
        .unwrap_or(pass.version);
    let changed = review
        .file_pairs(pass.version, end)
        .into_iter()
        .filter(|(old, new)| {
            let renamed = old.is_some() && new.is_some() && old != new;
            renamed
                || existing_entry(review, pass.version, old.as_deref())
                    != existing_entry(review, end, new.as_deref())
        })
        .filter_map(|(old, new)| new.or(old))
        .collect();

    Some(PassReport {
        review: id,
        pass,
        replies,
        opened,
        unanswered,
        changed,
    })
}

/// Return the [`FileEntry`] at `path` in `number` if the file exists there.
fn existing_entry<'a>(
    review: &'a Review,
    number: u32,
    path: Option<&str>,
) -> Option<&'a FileEntry> {
    review.entry(number, path?).filter(|entry| entry.exists())
}

/// Build a [`wire::DiffView`] between versions `from` and `to`, optionally
/// filtered to `only` (matching its path in either version).
///
/// `texts` must contain every blob returned by [`change_blobs`].
pub(crate) fn changes(
    id: ReviewId,
    review: &Review,
    [from, to]: [u32; 2],
    only: Option<&str>,
    texts: &Texts,
) -> wire::DiffView {
    let files = review
        .file_pairs(from, to)
        .into_iter()
        .filter(|(old, new)| {
            only.is_none_or(|only| old.as_deref() == Some(only) || new.as_deref() == Some(only))
        })
        .filter_map(|pair| pair_diff(review, [from, to], pair, texts))
        .collect();

    wire::DiffView {
        review: id.to_string(),
        from,
        to,
        files,
    }
}

/// Return the text blob hashes required by [`changes`] for versions `from` and
/// `to`.
pub(crate) fn change_blobs(review: &Review, [from, to]: [u32; 2]) -> BTreeSet<&str> {
    review
        .file_pairs(from, to)
        .into_iter()
        .flat_map(|(old, new)| {
            let old = old.and_then(|path| review.blob(from, &path));
            let new = new.and_then(|path| review.blob(to, &path));

            old.into_iter().chain(new)
        })
        .collect()
}

/// Compute the [`wire::FileDiff`] for a file paired across versions `from` and
/// `to`, or `None` if neither its content nor its path changed.
///
/// Binary files emit an entry without diff hunks or line ranges.
fn pair_diff(
    review: &Review,
    [from, to]: [u32; 2],
    (old, new): (Option<String>, Option<String>),
    texts: &Texts,
) -> Option<wire::FileDiff> {
    let before = existing_entry(review, from, old.as_deref());
    let after = existing_entry(review, to, new.as_deref());
    let renamed = before.is_some() && after.is_some() && old != new;
    let same = before.map(|entry| &entry.content) == after.map(|entry| &entry.content);
    let binary = [before, after]
        .into_iter()
        .flatten()
        .any(FileEntry::is_binary);
    let from_path = old.clone().filter(|_| renamed);
    let path = new.or(old)?;

    if !binary && !same {
        let text = |entry: Option<&FileEntry>| {
            let name = entry.and_then(FileEntry::blob)?;
            texts.get(name).map(String::as_str)
        };
        let diff = file_diff(&path, text(before), text(after))?;
        return Some(wire::FileDiff {
            from: from_path,
            ..diff
        });
    }

    let change = match (before, after) {
        (None, Some(_)) => wire::Change::Added,
        (Some(_), None) => wire::Change::Deleted,
        (Some(_), Some(_)) if !same => wire::Change::Modified,
        (Some(_), Some(_)) if renamed => wire::Change::Renamed,
        (None, None) | (Some(_), Some(_)) => return None,
    };

    Some(wire::FileDiff {
        path,
        from: from_path,
        change,
        binary,
        diff: String::new(),
        added: vec![],
        removed: vec![],
    })
}

/// How `path` changed from `old` to `new`, each `None` when the file was
/// absent; `None` when it didn't change.
///
/// The lines added, modified, and removed are placed in `new`, which a deleted
/// file has none of.
pub(crate) fn file_diff(
    path: &str,
    old: Option<&str>,
    new: Option<&str>,
) -> Option<wire::FileDiff> {
    let change = match (old, new) {
        (None, None) => return None,
        (Some(old), Some(new)) if old == new => return None,
        (None, Some(_)) => wire::Change::Added,
        (Some(_), None) => wire::Change::Deleted,
        (Some(_), Some(_)) => wire::Change::Modified,
    };
    let placed = new.map_or_default(|new| text::changes(old.unwrap_or_default(), new));

    Some(wire::FileDiff {
        path: path.to_owned(),
        from: None,
        change,
        binary: false,
        diff: hunks(old.unwrap_or_default(), new.unwrap_or_default()),
        added: placed.added,
        removed: placed.removed,
    })
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
