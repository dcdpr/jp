//! The `review_rename` tool handler for recording tracked-file moves.

use camino::Utf8Path;
use jp_plugin::message::ToolCall;
use jp_tool::Context as ToolContext;
use serde::Deserialize;

use super::{admit, ensure_same_checkout};
use crate::{
    cmd::Context,
    id::ReviewId,
    model::Role,
    paths,
    renaming::{self, RenameParams},
    store::now,
};

/// Arguments accepted by `review_rename`.
#[derive(Debug, Deserialize)]
pub(super) struct RenameArguments {
    review: String,

    /// Currently tracked path of the moved file, relative to the workspace
    /// root.
    from: String,

    /// New path of the file, relative to the workspace root.
    to: String,
}

/// Record that tracked file `args.from` moved to `args.to` on behalf of the
/// assistant, snapshotting the working tree as a new version.
///
/// Checks read access to `args.to` against `policy` before adding its text to
/// the review.
/// Refuses reviews belonging to a checkout other than `ctx`'s current checkout.
pub(super) fn rename(
    ctx: &Context<'_>,
    call: &ToolCall,
    policy: &ToolContext,
    args: &RenameArguments,
) -> Result<String, String> {
    let id: ReviewId = args.review.parse().map_err(|error| format!("{error}"))?;
    let (root, cwd) = ctx.bases();
    let to = paths::existing(&root, &cwd, &args.to)?;
    policy
        .check_read(Utf8Path::new(&to))
        .map_err(|error| format!("`rename` can't read {to}: {error}"))?;
    let at = now();

    let renamed = ctx.store.update(id, |review, blobs| {
        ensure_same_checkout(ctx.checkouts, review, id)?;
        admit(review, id, &call.conversation)?;
        renaming::record(ctx, id, review, blobs, RenameParams {
            from: &args.from,
            to: &to,
            checkout_root: &ctx.root,
            role: Role::Assistant,
            author: ctx.options.assistant.clone(),
            at,
        })
        .map_err(String::from)
    })?;

    Ok(format!(
        "Renamed {} to {} in {id} (version {}). The review tracks the file under its new path. \
         Refer to it by that path in subsequent calls.",
        renamed.from, renamed.to, renamed.version
    ))
}
