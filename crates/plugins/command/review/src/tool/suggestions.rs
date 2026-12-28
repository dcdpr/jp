//! `review_apply`: applying suggestions to the workspace files as written,
//! several in one call, each succeeding or failing on its own.
//!
//! [`crate::apply`] splices the text; this module reads and writes the files,
//! records the versions on either side of the change, and answers each
//! suggestion applied with `accept`.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Write as _},
    ops,
};

use camino::Utf8Path;
use chrono::{DateTime, Utc};
use jp_tool::Context as ToolContext;
use serde::Deserialize;

use super::{Writer, admit, bounded};
use crate::{
    anchor::{Anchor, Target},
    apply,
    id::{CommentRef, ReviewId},
    model::{Comment, Reply, Review, Role, Status, Verdict},
    render, snapshot,
    store::{Blobs, now},
    text::{LineMap, Range, Text},
};

/// What `review_apply` replies with on each suggestion it applied, when the
/// call gives no `body`.
const APPLIED: &str = "Applied as suggested.";

/// What `review_apply` takes.
#[derive(Debug, Deserialize)]
pub(super) struct ApplyArguments {
    /// The suggestions to apply, as the pass message names them.
    comments: Vec<String>,

    /// The reply each applied suggestion gets; [`APPLIED`] when absent.
    #[serde(default)]
    body: Option<String>,
}

/// What became of one suggestion `review_apply` was asked for: applied, with
/// where its replacement stands unless it deleted its text, or why not.
type Applied = Result<Option<Anchor>, String>;

impl Writer<'_> {
    /// Apply the suggestions `args` names, each replied to with `accept` and
    /// pointing at its new text; a suggestion that can't be applied is reported
    /// and leaves the others to apply.
    ///
    /// The working tree is recorded before, so a suggestion applies only where
    /// its text stands unchanged, and after, so each reply's change is placed
    /// in the version holding it.
    /// Fails only when no suggestion was applied.
    pub(super) fn apply(
        &self,
        policy: &ToolContext,
        args: &ApplyArguments,
    ) -> Result<String, String> {
        let body = bounded(
            args.body.as_deref().unwrap_or(APPLIED),
            self.options.max_chars,
        )?;
        let (id, named) = named(&args.comments)?;
        let at = now();

        let outcomes = self.store.update(id, |review, blobs| {
            admit(review, id, self.conversation)?;
            review.writable().map_err(|refusal| refusal.message(id))?;
            let numbers: Vec<u32> = named.iter().map(|comment| comment.number).collect();
            let spliced = Spliced::plan(self.root, policy, review, blobs, id, &numbers, at)?;
            let reply = Reply {
                role: Role::Assistant,
                author: self.options.assistant.clone(),
                created_at: at,
                body: body.clone(),
                verdict: Some(Verdict::Accept),
                pass: None,
                change: None,
                reference: None,
                proposed: None,
            };

            Ok::<_, String>(spliced.write(self.root, review, blobs, id, &reply))
        })?;

        let lines: Vec<String> = named
            .iter()
            .map(|comment| match outcomes.get(&comment.number) {
                Some(Ok(Some(anchor))) => format!(
                    "Applied {comment}; the change is at {}.",
                    render::written(anchor)
                ),
                Some(Ok(None)) => format!("Applied {comment}, which deletes its text."),
                Some(Err(why)) => format!("Didn't apply {comment}: {why}"),
                None => format!("Didn't apply {comment}."),
            })
            .collect();
        let text = lines.join("\n");
        if outcomes.values().any(Result::is_ok) {
            return Ok(text);
        }

        Err(text)
    }
}

/// Parse and deduplicate `comments` in order, verifying that all belong to the
/// same review.
fn named(comments: &[String]) -> Result<(ReviewId, Vec<CommentRef>), String> {
    let mut named: Vec<CommentRef> = vec![];
    for comment in comments {
        let comment: CommentRef = comment.parse()?;
        if !named.contains(&comment) {
            named.push(comment);
        }
    }
    let Some(id) = named.first().map(|comment| comment.review) else {
        return Err("`comments` must list at least one suggestion to apply.".to_owned());
    };
    if let Some(other) = named.iter().find(|comment| comment.review != id) {
        return Err(format!(
            "{other} is not in {id}; apply one review's suggestions at a time."
        ));
    }

    Ok((id, named))
}

/// The suggestions of one `review_apply` call, spliced into their files' text
/// and not yet written.
struct Spliced {
    /// Each file's text as the suggestions were spliced into it, and its new
    /// text with the comments applied to it and the bytes their replacements
    /// take.
    files: BTreeMap<String, (String, apply::Spliced)>,

    /// What became of each suggestion already, by comment number: those that
    /// can't apply, and those skipped for overlapping another.
    refused: BTreeMap<u32, String>,
}

impl Spliced {
    /// Record the working tree, then splice the suggestions of comments
    /// `numbers` of `review` into the text it holds.
    fn plan(
        root: &Utf8Path,
        policy: &ToolContext,
        review: &mut Review,
        blobs: &Blobs,
        id: ReviewId,
        numbers: &[u32],
        at: DateTime<Utc>,
    ) -> Result<Self, String> {
        let before = snapshot::record(root, review, blobs, at)?;
        let mut edits: BTreeMap<String, Vec<apply::Edit>> = BTreeMap::new();
        let mut refused = BTreeMap::new();
        for &number in numbers {
            let comment = CommentRef { review: id, number };
            match edit_for(policy, review, blobs, comment, before) {
                Ok((path, edit)) => edits.entry(path).or_default().push(edit),
                Err(why) => {
                    refused.insert(number, why);
                }
            }
        }

        let mut files = BTreeMap::new();
        for (path, edits) in edits {
            let name = review.blob(before, &path).unwrap_or_default();
            let base = blobs.get(name)?;
            let spliced = apply::splice(&base, edits);
            for (number, first) in &spliced.overlapping {
                refused.insert(
                    *number,
                    format!("its text overlaps {}, which applied first.", CommentRef {
                        review: id,
                        number: *first,
                    }),
                );
            }
            files.insert(path, (base, spliced));
        }

        Ok(Self { files, refused })
    }

    /// Write each file, record the working tree, and answer each suggestion
    /// applied with `reply`, pointing at its new text, returning what became of
    /// each.
    ///
    /// A file that can't be written fails the suggestions in it alone.
    fn write(
        self,
        root: &Utf8Path,
        review: &mut Review,
        blobs: &Blobs,
        id: ReviewId,
        reply: &Reply,
    ) -> BTreeMap<u32, Applied> {
        let mut outcomes: BTreeMap<u32, Applied> = self
            .refused
            .into_iter()
            .map(|(number, why)| (number, Err(why)))
            .collect();
        let written = write_files(root, self.files, &mut outcomes);
        if written.is_empty() {
            return outcomes;
        }

        let after = match snapshot::record(root, review, blobs, reply.created_at) {
            Ok(after) => after,
            Err(error) => {
                for (number, _) in written.iter().flat_map(|(_, spliced)| &spliced.applied) {
                    let why = format!("applied, and the files couldn't be recorded: {error}");
                    outcomes.insert(*number, Err(why));
                }
                return outcomes;
            }
        };

        for (path, spliced) in written {
            let text = Text::new(&spliced.text);
            for (number, bytes) in spliced.applied {
                let change = (!bytes.is_empty())
                    .then(|| text.span_of(bytes))
                    .flatten()
                    .map(|range| Anchor {
                        version: after,
                        target: Target::Range(path.clone(), range),
                    });
                let reply = Reply {
                    change: change.clone(),
                    ..reply.clone()
                };
                let outcome = review
                    .answer(number, reply)
                    .map(|()| change)
                    .map_err(|refusal| refusal.message(id));
                outcomes.insert(number, outcome);
            }
        }

        outcomes
    }
}

/// Write the new text of each file in `files` that a suggestion applied to,
/// returning those written.
///
/// A file is written only while it still holds the text the suggestions were
/// spliced into, and is replaced whole, so it holds either its old text or its
/// new one.
/// A file that changed since, or can't be read or written, fails the
/// suggestions applied to it, in `outcomes`.
/// A write can still land between the read and the replacement: nothing that
/// edits the file takes a lock.
fn write_files(
    root: &Utf8Path,
    files: BTreeMap<String, (String, apply::Spliced)>,
    outcomes: &mut BTreeMap<u32, Applied>,
) -> Vec<(String, apply::Spliced)> {
    let mut written = vec![];
    for (path, (base, spliced)) in files {
        if spliced.applied.is_empty() {
            continue;
        }
        match write_file(root, &path, &base, &spliced.text) {
            Ok(()) => written.push((path, spliced)),
            Err(why) => {
                for (number, _) in spliced.applied {
                    outcomes.insert(number, Err(why.clone()));
                }
            }
        }
    }

    written
}

/// Replace `path`, under `root`, with `text`, when it holds `base`.
///
/// The new text goes to a file beside the one it replaces, with the same
/// permissions, and is renamed over it; a symlink is followed, so the file it
/// points to is the one replaced.
fn write_file(root: &Utf8Path, path: &str, base: &str, text: &str) -> Result<(), String> {
    let unread = |error: io::Error| format!("{path} couldn't be read: {error}");
    let target = root.join(path).canonicalize_utf8().map_err(unread)?;
    let held = fs::read_to_string(&target).map_err(unread)?;
    if held != base {
        return Err(format!(
            "{path} changed while the suggestions were applied; apply them again."
        ));
    }

    let permissions = fs::metadata(&target).map_err(unread)?.permissions();
    let name = target.file_name().unwrap_or(path);
    let temp = target.with_file_name(format!(".{name}.review-apply"));
    let replaced = File::create(&temp)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| fs::set_permissions(&temp, permissions))
        .and_then(|()| fs::rename(&temp, &target));

    replaced.map_err(|error| {
        drop(fs::remove_file(&temp));
        format!("{path} couldn't be written: {error}")
    })
}

/// The edit applying the suggestion of `comment` to the text its file holds in
/// version `before`, with the file's path.
///
/// Refused when the comment is no suggestion waiting on the assistant, the
/// reviewer didn't ask for its change ([`asked_for`]), the call may not change
/// its file, or the text it replaces changed since it was written.
fn edit_for(
    policy: &ToolContext,
    review: &Review,
    blobs: &Blobs,
    comment: CommentRef,
    before: u32,
) -> Result<(String, apply::Edit), String> {
    let found = review
        .comment(comment.number)
        .map_err(|refusal| refusal.message(comment.review))?;
    let (Some(replacement), Target::Range(path, range)) =
        (&found.content.suggestion, &found.content.anchor.target)
    else {
        return Err(
            "it suggests no change; make the change and reply with `review_reply`.".to_owned(),
        );
    };
    asked_for(found)?;
    if found.status() != Status::Open || !found.awaits_assistant() {
        return Err(format!(
            "it isn't waiting on you: it is {}, and you spoke last or it wasn't sent.",
            found.status()
        ));
    }
    policy
        .check_update(Utf8Path::new(path))
        .map_err(|error| format!("{path} can't be changed: {error}"))?;
    let bytes = standing(
        review,
        blobs,
        path,
        *range,
        found.content.anchor.version,
        before,
    )?;

    Ok((path.clone(), apply::Edit {
        number: comment.number,
        bytes,
        replacement: replacement.clone(),
    }))
}

/// Refuse to apply the suggestion of `comment` when a delegated review proposed
/// it and the reviewer didn't ask for its change.
///
/// The reviewer who dismissed it and shared it asks only for the assistant's
/// view.
/// The reviewer who referred it asks for an evaluation first, so it applies
/// once the assistant has replied to it and the reviewer wrote in its thread
/// again.
fn asked_for(comment: &Comment) -> Result<(), String> {
    let Some(proposal) = &comment.proposal else {
        return Ok(());
    };
    if proposal.dismissed_at.is_some() {
        return Err(
            "the reviewer dismissed it and asks only for your view; reply with `review_reply`."
                .to_owned(),
        );
    }
    let evaluated = comment
        .replies
        .iter()
        .any(|reply| reply.role == Role::Assistant);
    if proposal.referred_at.is_some() && !evaluated {
        return Err(
            "the reviewer referred it for you to evaluate first; reply with `review_reply`, and \
             apply it once the reviewer asks for the change."
                .to_owned(),
        );
    }

    Ok(())
}

/// The bytes the text `range` of `path` covered in version `written` takes in
/// version `now`, when it stands there unchanged.
fn standing(
    review: &Review,
    blobs: &Blobs,
    path: &str,
    range: Range,
    written: u32,
    now: u32,
) -> Result<ops::Range<usize>, String> {
    let changed = || {
        "the text it replaces changed since it was written; make the change by hand, or say why \
         not."
            .to_owned()
    };
    let old = review
        .blob(written, path)
        .map(|name| blobs.get(name))
        .transpose()?
        .ok_or_else(changed)?;
    let new = review
        .blob(now, path)
        .map(|name| blobs.get(name))
        .transpose()?
        .ok_or_else(|| format!("{path} is missing from the working tree."))?;
    let (old, new) = (Text::new(&old), Text::new(&new));
    let projected = LineMap::new(&old, &new)
        .project(range)
        .ok_or_else(changed)?;
    // Table rows compare with their padding collapsed, so lines can match whose
    // bytes don't; a suggestion replaces exactly the text it was written on.
    if new.excerpt(projected) != old.excerpt(range) {
        return Err(changed());
    }

    new.bytes(projected).ok_or_else(changed)
}

#[cfg(test)]
#[path = "suggestions_tests.rs"]
mod tests;
