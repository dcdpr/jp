//! `jp review apply` and `jp review reject`: applying or rejecting an
//! assistant's suggested replacement.
//!
//! Applying a suggestion writes its replacement to the workspace file using the
//! same mechanism as `review_apply`:
//!
//! 1. Snapshot the working tree as a new version if it changed, and verify that
//!    the target text is unchanged.
//! 2. Splice the replacement and atomically replace the file ([`crate::apply`],
//!    [`crate::rewrite`]).
//! 3. Snapshot the working tree again, mark the suggestion applied, and point
//!    the reply's `change` anchor at the written text.
//!
//! Only the replacement stored by the assistant is written, and never while a
//! pass or delegated review is running.
//! Both applying and rejecting resolve the comment ([`crate::suggestion`]).

use chrono::{DateTime, Utc};

use crate::{
    Output,
    anchor::{Anchor, Target},
    apply,
    cmd::Context,
    comments,
    id::CommentRef,
    model::{Failure, Refusal, Review},
    render, rewrite,
    snapshot::Tree,
    store::{Blobs, Store, now},
    suggestion::{Suggestion, SuggestionRefusal},
    text::Text,
};

/// Apply the pending suggestion on `comment` and format the command output.
pub(crate) fn apply_command(ctx: &Context<'_>, comment: CommentRef) -> Result<Output, String> {
    let root = ctx.checkout_root(comment.review)?;
    let change = apply(&ctx.store, &ctx.tree_in(&root), comment)?;
    if ctx.format.is_json() {
        return comments::show(ctx, comment);
    }

    Ok(match change {
        Some(change) => format!(
            "Applied the suggestion on {comment} at {} and resolved the comment.\n",
            render::written(&change)
        ),
        None => {
            format!(
                "Applied the suggestion on {comment} (deleted the target text) and resolved the \
                 comment.\n"
            )
        }
    }
    .into())
}

/// Reject the pending suggestion on `comment` and format the command output.
pub(crate) fn reject_command(ctx: &Context<'_>, comment: CommentRef) -> Result<Output, String> {
    reject(&ctx.store, comment)?;
    if ctx.format.is_json() {
        return comments::show(ctx, comment);
    }

    Ok(format!("Rejected the suggestion on {comment} and resolved the comment.\n").into())
}

/// Write the pending suggestion on `comment` to its file in `tree`, mark it
/// applied, and resolve the comment.
///
/// Returns the anchor of the written replacement in the new version, or `None`
/// if the suggestion deleted its target text.
/// Refused while a pass or delegated review is running, or if the target text
/// has changed since the suggestion was created.
pub(crate) fn apply(
    store: &Store,
    tree: &Tree<'_>,
    comment: CommentRef,
) -> Result<Option<Anchor>, Failure> {
    let id = comment.review;
    let at = now();

    store.update(id, |review, blobs| {
        let refused = |refusal: Refusal| Failure::Refused(id, refusal);
        // A running pass or delegated review may be editing files or reading
        // snapshots concurrently.
        review.idle().map_err(refused)?;
        let suggestion = review
            .pending_suggestion(comment.number)
            .map_err(refused)?
            .clone();
        let change = write_suggestion(tree, review, blobs, comment, &suggestion, at)?;
        review
            .apply_suggestion(comment.number, at, change.clone())
            .map_err(refused)?;

        Ok(change)
    })
}

/// Mark the pending suggestion on `comment` rejected and resolve the comment.
pub(crate) fn reject(store: &Store, comment: CommentRef) -> Result<(), Failure> {
    let id = comment.review;
    let at = now();

    store.update(id, |review, _| {
        review
            .reject_suggestion(comment.number, at)
            .map_err(|refusal| Failure::Refused(id, refusal))
    })
}

/// Splice `suggestion` into its target file in `tree`, recording snapshots
/// before and after the write, and return the anchor of the written replacement
/// in the post-write version.
///
/// Follows renames to write to the current file path.
/// Refuses the write if the target text in the working tree has changed since
/// the suggestion was created.
fn write_suggestion(
    tree: &Tree<'_>,
    review: &mut Review,
    blobs: &Blobs,
    comment: CommentRef,
    suggestion: &Suggestion,
    at: DateTime<Utc>,
) -> Result<Option<Anchor>, Failure> {
    let outdated = || {
        let refusal = Refusal::Suggestion(comment.number, SuggestionRefusal::Outdated);
        Failure::Refused(comment.review, refusal)
    };
    let Target::Range(path, range) = &suggestion.anchor.target else {
        return Err(outdated());
    };

    let before = tree.record(review, blobs, at)?;
    let written = suggestion.anchor.version;
    let (path, bytes) =
        rewrite::unchanged_byte_range(review, blobs, path, *range, written, before)?
            .ok_or_else(outdated)?;
    let path = &path;
    let base = blobs.get(review.blob(before, path).unwrap_or_default())?;
    let spliced = apply::splice(&base, vec![apply::Edit {
        number: comment.number,
        bytes,
        replacement: suggestion.replacement.clone(),
    }]);
    rewrite::replace(tree.root, path, &base, &spliced.text)?;

    let after = tree.record(review, blobs, at).map_err(|error| {
        format!(
            "Wrote the suggestion on {comment} to {path}, but failed to record the new version: \
             {error}"
        )
    })?;
    let text = Text::new(&spliced.text);
    let change = spliced
        .applied
        .into_iter()
        .find(|(_, bytes)| !bytes.is_empty())
        .and_then(|(_, bytes)| text.span_of(bytes))
        .map(|range| Anchor {
            version: after,
            target: Target::Range(path.clone(), range),
        });

    Ok(change)
}
