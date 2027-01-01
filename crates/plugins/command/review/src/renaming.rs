//! Recording tracked-file renames for `jp review rename`, the `review_rename`
//! tool, and the HTTP API.
//!
//! Recording a rename does not move files on disk; the file must already be
//! moved in the working tree (by an editor, git, or a command such as `jp rfd
//! rename`).
//! [`record`] verifies that no file remains at the old path and that a file
//! exists at the new path, snapshots the working tree, and updates the review
//! via [`crate::renames`].
//! It reads the files in the review's checkout ([`Context::checkout_root`]),
//! whichever checkout the command or server runs in.
//!
//! [`missing_file_warnings`] formats warnings for tracked files missing from
//! the working tree.

use std::borrow::Cow;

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
    store::{Blobs, now},
};

/// Parameters for recording a tracked-file rename from the CLI, a tool call, or
/// an HTTP request.
pub(crate) struct RenameParams<'a> {
    /// Currently tracked path, relative to `cwd` or the workspace root.
    pub from: &'a str,

    /// New path, relative to `cwd` or the workspace root.
    pub to: &'a str,

    /// Root directory of the review's checkout, where the moved file is read.
    pub checkout_root: &'a Utf8Path,

    pub role: Role,
    pub author: String,
    pub at: DateTime<Utc>,
}

/// Handle `jp review rename`: record that tracked file `from` moved to `to`.
pub(crate) fn rename(
    ctx: &Context<'_>,
    id: ReviewId,
    from: &str,
    to: &str,
) -> Result<Output, String> {
    let author = author::resolve(&ctx.root, ctx.config)?;
    let at = now();
    let checkout_root = ctx.checkout_root(id)?;

    let renamed = ctx.store.update(id, |review, blobs| {
        record(ctx, id, review, blobs, RenameParams {
            from,
            to,
            checkout_root: &checkout_root,
            role: Role::Reviewer,
            author,
            at,
        })
    })?;

    if ctx.format.is_json() {
        return json(&renamed);
    }

    Ok(format!(
        "Renamed {} to {} in {id} (version {}).\n",
        renamed.from, renamed.to, renamed.version
    )
    .into())
}

/// Validate and record a tracked-file rename on `review`, snapshotting the
/// working tree as the next version.
///
/// Fails unless `params.from` is currently tracked with no file left at that
/// path in the working tree, and `params.to` is an untracked file inside the
/// workspace.
/// Working-tree checks read from `params.checkout_root`; user-supplied paths
/// resolve against the invoking checkout because tracked paths are identical
/// relative to every checkout root.
/// The caller must hold the review lock (for example, inside
/// [`crate::store::Store::update`]).
pub(crate) fn record(
    ctx: &Context<'_>,
    id: ReviewId,
    review: &mut Review,
    blobs: &Blobs,
    params: RenameParams<'_>,
) -> Result<Renamed, Failure> {
    let refused = |refusal: Refusal| Failure::Refused(id, refusal);
    let (root, cwd) = ctx.bases();

    // Match only currently tracked paths; former paths refer to a file that was
    // already renamed.
    let tracked = |path: &str| review.paths.iter().find(|found| *found == path).cloned();
    let from =
        paths::tracked(&root, &cwd, params.from, tracked).unwrap_or_else(|| params.from.to_owned());
    let tree = params.checkout_root;
    let to = paths::existing_in(tree, &root, &cwd, params.to).map_err(Failure::Invalid)?;
    let paths = review.paths_after_rename(&from, &to).map_err(refused)?;
    // A directory at `from` does not block the rename (for example, moving
    // `notes` to `notes/README.md`).
    if tree.join(&from).is_file() {
        return Err(refused(RenameRefusal::StillPresent(from).into()));
    }

    let contents = snapshot::working_tree(tree, &paths).map_err(Failure::Invalid)?;
    let (files, texts) = snapshot::manifest(contents, &ctx.options.generated());
    for text in &texts {
        blobs.put(text)?;
    }
    let version = review
        .rename(
            NewRename {
                from: from.clone(),
                to: to.clone(),
                role: params.role,
                author: params.author,
                created_at: params.at,
            },
            files,
        )
        .map_err(refused)?;

    Ok(Renamed {
        review: id.to_string(),
        from,
        to,
        version,
    })
}

/// Return warnings for tracked files missing from the working tree under
/// `root`, with the `jp review rename` command to record a move.
///
/// The path in the command is quoted for a POSIX shell when it needs quoting.
/// Returns an empty list for closed reviews (which cannot record renames) and
/// when `root` does not exist on disk (so removed checkouts do not report
/// missing files).
pub(crate) fn missing_file_warnings(root: &Utf8Path, id: ReviewId, review: &Review) -> Vec<String> {
    if review.state() == State::Closed || !root.is_dir() {
        return vec![];
    }

    snapshot::missing(root, &review.paths)
        .into_iter()
        .map(|path| {
            // `shlex::try_quote` only fails on NUL bytes, which filesystem
            // paths cannot contain.
            let quoted = shlex::try_quote(&path).unwrap_or(Cow::Borrowed(&path));
            format!(
                "{path} is missing from the working tree. If it moved, record the new path with \
                 `jp review rename {id} {quoted} <NEW-PATH>`."
            )
        })
        .collect()
}

#[cfg(test)]
#[path = "renaming_tests.rs"]
mod tests;
