//! `review_apply`: applying suggestions to the workspace files as written,
//! several in one call, each succeeding or failing on its own.
//!
//! [`crate::apply`] splices the text and [`crate::rewrite`] writes a file; this
//! module records the versions on either side of the change, and answers each
//! suggestion applied with `accept`.

use std::collections::BTreeMap;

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
    render, rewrite,
    snapshot::Tree,
    store::{Actor, Blobs, now},
    text::Text,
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

        let outcomes = self.store.update(id, Actor::Run, |review, blobs| {
            admit(review, id, self.conversation)?;
            review.writable().map_err(|refusal| refusal.message(id))?;
            let numbers: Vec<u32> = named.iter().map(|comment| comment.number).collect();
            let tree = self.tree();
            let spliced = Spliced::plan(&tree, policy, review, blobs, id, &numbers, at)?;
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
                suggestion: None,
            };

            Ok::<_, String>(spliced.write(&tree, review, blobs, id, &reply))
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
        tree: &Tree<'_>,
        policy: &ToolContext,
        review: &mut Review,
        blobs: &Blobs,
        id: ReviewId,
        numbers: &[u32],
        at: DateTime<Utc>,
    ) -> Result<Self, String> {
        let before = tree.record(review, blobs, at)?;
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
        tree: &Tree<'_>,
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
        let written = write_files(tree.root, self.files, &mut outcomes);
        if written.is_empty() {
            return outcomes;
        }

        let after = match tree.record(review, blobs, reply.created_at) {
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
        match rewrite::replace(root, &path, &base, &spliced.text) {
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

/// Build the edit applying the suggestion on `comment` to version `before`,
/// returning the file path in `before` alongside the edit.
///
/// Refused when the comment is not a suggestion waiting on the assistant, the
/// proposal cannot be applied yet ([`check_apply_allowed`]), the call may not
/// modify its file, or the target text changed since the suggestion was
/// written.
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
    check_apply_allowed(found)?;
    if found.status() != Status::Open || !found.awaits_assistant() {
        return Err(format!(
            "it isn't waiting on you: it is {}, and you spoke last or it wasn't sent.",
            found.status()
        ));
    }
    let (path, bytes) = rewrite::unchanged_byte_range(
        review,
        blobs,
        path,
        *range,
        found.content.anchor.version,
        before,
    )?
    .ok_or(
        "the text it replaces changed since it was written; make the change by hand, or say why \
         not.",
    )?;
    policy
        .check_update(Utf8Path::new(&path))
        .map_err(|error| format!("{path} can't be changed: {error}"))?;

    Ok((path, apply::Edit {
        number: comment.number,
        bytes,
        replacement: replacement.clone(),
    }))
}

/// Verify that a delegated proposal's suggestion may be applied directly.
///
/// Dismissed (shared) proposals ask only for the assistant's opinion.
/// Proposals referred without edits require an assistant evaluation reply
/// first, so the suggestion can only be applied after the assistant has replied
/// and the reviewer responds in the thread.
/// Proposals referred with edits allowed can be applied immediately.
fn check_apply_allowed(comment: &Comment) -> Result<(), String> {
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
    if proposal.referred_at.is_some() && !proposal.edit && !evaluated {
        return Err(
            "the reviewer referred it for you to evaluate first; reply with `review_reply`, and \
             apply it once the reviewer asks for the change."
                .to_owned(),
        );
    }

    Ok(())
}

#[cfg(test)]
#[path = "suggestions_tests.rs"]
mod tests;
