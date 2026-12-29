//! `jp review apply` and `reject`: the reviewer's answer to a suggestion an
//! assistant's reply carries.
//!
//! Applying one writes its replacement to the workspace file, the way
//! `review_apply` writes a reviewer's suggestion for the assistant:
//!
//! 1. Record the working tree as a new version when it changed, and find the
//!    text the suggestion replaces in it; a suggestion whose text changed since
//!    isn't applied.
//! 2. Replace the file with the text spliced ([`crate::apply`],
//!    [`crate::rewrite`]).
//! 3. Record the working tree again, and the suggestion as applied, pointing
//!    its reply's change at the new text.
//!
//! Only the text the assistant stored is written, to the file its range names,
//! and never while a pass or delegated review runs.
//! Either answer resolves the comment ([`crate::suggestion`]).

use camino::Utf8Path;
use chrono::{DateTime, Utc};

use crate::{
    Output,
    anchor::{Anchor, Target},
    apply,
    cmd::Context,
    comments,
    id::CommentRef,
    model::{Failure, Refusal, Review},
    render, rewrite, snapshot,
    store::{Blobs, Store, now},
    suggestion::{Suggestion, Unanswerable},
    text::Text,
};

/// Apply the suggestion waiting on `comment`, and say where its replacement
/// stands.
pub(crate) fn apply_command(ctx: &Context<'_>, comment: CommentRef) -> Result<Output, String> {
    let change = apply(&ctx.store, &ctx.root, comment)?;
    if ctx.format.is_json() {
        return comments::show(ctx, comment);
    }

    Ok(match change {
        Some(change) => format!(
            "Applied the suggestion on {comment}, at {}, and resolved it.\n",
            render::written(&change)
        ),
        None => {
            format!(
                "Applied the suggestion on {comment}, which deletes its text, and resolved it.\n"
            )
        }
    }
    .into())
}

/// Reject the suggestion waiting on `comment`.
pub(crate) fn reject_command(ctx: &Context<'_>, comment: CommentRef) -> Result<Output, String> {
    reject(&ctx.store, comment)?;
    if ctx.format.is_json() {
        return comments::show(ctx, comment);
    }

    Ok(format!("Rejected the suggestion on {comment}, and resolved it.\n").into())
}

/// Write the suggestion waiting on `comment` to its file under `root`, record
/// it as applied, and resolve the comment, returning where the replacement
/// stands; `None` for a suggestion that deleted its text.
///
/// Refused while a pass or delegated review runs, and when the text the
/// suggestion replaces changed since the assistant made it.
pub(crate) fn apply(
    store: &Store,
    root: &Utf8Path,
    comment: CommentRef,
) -> Result<Option<Anchor>, Failure> {
    let id = comment.review;
    let at = now();

    store.update(id, |review, blobs| {
        let refused = |refusal: Refusal| Failure::Refused(id, refusal);
        // The turn of a pass edits the files, and the version recorded when it
        // ends is the one holding them.
        review.idle().map_err(refused)?;
        let suggestion = review
            .pending_suggestion(comment.number)
            .map_err(refused)?
            .clone();
        let change = write(root, review, blobs, comment, &suggestion, at)?;
        review
            .apply_suggestion(comment.number, at, change.clone())
            .map_err(refused)?;

        Ok(change)
    })
}

/// Record the suggestion waiting on `comment` as rejected, and resolve the
/// comment.
pub(crate) fn reject(store: &Store, comment: CommentRef) -> Result<(), Failure> {
    let id = comment.review;
    let at = now();

    store.update(id, |review, _| {
        review
            .reject_suggestion(comment.number, at)
            .map_err(|refusal| Failure::Refused(id, refusal))
    })
}

/// Write the replacement of `suggestion`, made on `comment`, to its file under
/// `root`, recording the working tree of `review` before and after, and return
/// where the replacement stands in the version recorded after.
///
/// The file is written only when the text the suggestion replaces stands in the
/// working tree as it was when the assistant suggested the change.
fn write(
    root: &Utf8Path,
    review: &mut Review,
    blobs: &Blobs,
    comment: CommentRef,
    suggestion: &Suggestion,
    at: DateTime<Utc>,
) -> Result<Option<Anchor>, Failure> {
    let outdated = || {
        let refusal = Refusal::Suggestion(comment.number, Unanswerable::Outdated);
        Failure::Refused(comment.review, refusal)
    };
    let Target::Range(path, range) = &suggestion.anchor.target else {
        return Err(outdated());
    };

    let before = snapshot::record(root, review, blobs, at)?;
    let written = suggestion.anchor.version;
    let bytes =
        rewrite::standing(review, blobs, path, *range, written, before)?.ok_or_else(outdated)?;
    let base = blobs.get(review.blob(before, path).unwrap_or_default())?;
    let spliced = apply::splice(&base, vec![apply::Edit {
        number: comment.number,
        bytes,
        replacement: suggestion.replacement.clone(),
    }]);
    rewrite::replace(root, path, &base, &spliced.text)?;

    let after = snapshot::record(root, review, blobs, at).map_err(|error| {
        format!(
            "The suggestion on {comment} is written to {path}, and the files couldn't be \
             recorded: {error}"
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
