//! Recording that a tracked file moved: `jp review rename`, and the operation
//! it shares with the `review_rename` tool and the HTTP API.
//!
//! A rename records a move already made in the working tree, by an editor, a
//! version control system, or a command such as `jp rfd rename`.
//! [`record`] checks that the working tree agrees (the old path holds nothing
//! and the new one holds a file), snapshots the tracked files at their new
//! paths, and has the review rename the file ([`crate::renames`]).
//!
//! [`missing_notes`] is how the commands point at a rename that wasn't
//! recorded: a tracked file the working tree no longer holds.

use camino::Utf8Path;
use chrono::{DateTime, Utc};
use doc::author;
use jp_review_api::Renamed;

use crate::{
    Output,
    cmd::{Context, json},
    id::ReviewId,
    model::{Failure, Refusal, Review, Role, State},
    paths,
    renames::{NewRename, RenameRefusal},
    snapshot,
    store::{self, Blobs, now},
};

/// A rename, as a command, a tool call, or a request asks for it.
pub(crate) struct Asked<'a> {
    /// The tracked file, relative to the current directory or the workspace
    /// root.
    pub from: &'a str,

    /// The file it became, relative to the current directory or the workspace
    /// root.
    pub to: &'a str,

    pub role: Role,
    pub author: String,
    pub at: DateTime<Utc>,
}

/// `jp review rename`: record that the tracked file `from` of the review `id`
/// is at `to`.
pub(crate) fn rename(
    ctx: &Context<'_>,
    id: ReviewId,
    from: &str,
    to: &str,
) -> Result<Output, String> {
    let author = author::resolve(&ctx.root, ctx.config)?;
    let at = now();

    let renamed = ctx.store.update(id, |review, blobs| {
        record(ctx, id, review, blobs, Asked {
            from,
            to,
            role: Role::Reviewer,
            author,
            at,
        })
    })?;

    if ctx.format.is_json() {
        return json(&renamed);
    }

    Ok(format!(
        "Renamed {} to {} in {id}, as version {}.\n",
        renamed.from, renamed.to, renamed.version
    )
    .into())
}

/// Record in `review`, the review `id`, that the tracked file `asked.from` is
/// at `asked.to`, and the working tree as the version that holds it there.
///
/// Refused unless the working tree shows the move: nothing at the old path, and
/// a file of UTF-8 text at the new one, inside the workspace.
/// The caller holds the review's lock, as inside [`store::Store::update`].
pub(crate) fn record(
    ctx: &Context<'_>,
    id: ReviewId,
    review: &mut Review,
    blobs: &Blobs,
    asked: Asked<'_>,
) -> Result<Renamed, Failure> {
    let refused = |refusal: Refusal| Failure::Refused(id, refusal);
    let (root, cwd) = ctx.bases();

    // Only a path the review tracks now: one it tracked before a rename names
    // a file that moved already.
    let tracked = |path: &str| review.paths.iter().find(|found| *found == path).cloned();
    let from =
        paths::tracked(&root, &cwd, asked.from, tracked).unwrap_or_else(|| asked.from.to_owned());
    let to = paths::existing(&root, &cwd, asked.to).map_err(Failure::Invalid)?;
    let paths = review.paths_renamed(&from, &to).map_err(refused)?;
    if ctx.root.join(&from).exists() {
        return Err(refused(RenameRefusal::StillPresent(from).into()));
    }

    let contents = snapshot::working_tree(&ctx.root, &paths).map_err(Failure::Invalid)?;
    for text in contents.values().flatten() {
        blobs.put(text)?;
    }
    let version = review
        .rename(
            NewRename {
                from: from.clone(),
                to: to.clone(),
                role: asked.role,
                author: asked.author,
                created_at: asked.at,
            },
            store::manifest(&contents),
        )
        .map_err(refused)?;

    Ok(Renamed {
        review: id.to_string(),
        from,
        to,
        version,
    })
}

/// What to tell the reviewer of each file `review`, the review `id`, tracks
/// that the working tree under `root` no longer holds: that it is gone, and the
/// command that records where it moved.
///
/// Nothing for a closed review, which takes no rename.
pub(crate) fn missing_notes(root: &Utf8Path, id: ReviewId, review: &Review) -> Vec<String> {
    if review.state() == State::Closed {
        return vec![];
    }

    snapshot::missing(root, &review.paths)
        .into_iter()
        .map(|path| {
            format!(
                "{path} is gone from the working tree. If it moved, record where with `jp review \
                 rename {id} {path} <NEW-PATH>`."
            )
        })
        .collect()
}

#[cfg(test)]
#[path = "renaming_tests.rs"]
mod tests;
