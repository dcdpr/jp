//! The `review_rename` tool: the assistant records that a tracked file it moved
//! is at another path.

use camino::Utf8Path;
use jp_plugin::message::{InitMessage, ToolCall};
use jp_tool::Context as ToolContext;
use serde::Deserialize;

use super::admit;
use crate::{
    cmd::Context,
    id::ReviewId,
    model::Role,
    options::Options,
    paths,
    renaming::{self, Asked},
    store::now,
};

/// What `review_rename` takes.
#[derive(Debug, Deserialize)]
pub(super) struct RenameArguments {
    review: String,

    /// The file as the review tracks it, relative to the workspace root.
    from: String,

    /// The path the file moved to, relative to the workspace root.
    to: String,
}

/// Record that the tracked file `args.from` is at `args.to`, on behalf of the
/// assistant, and the working tree as a new version.
///
/// The file at the new path becomes part of the review, whose versions hold its
/// text, so it must be readable under the call's access policy.
pub(super) fn rename(
    init: &InitMessage,
    call: &ToolCall,
    options: &Options,
    policy: &ToolContext,
    args: &RenameArguments,
) -> Result<String, String> {
    let id: ReviewId = args.review.parse().map_err(|error| format!("{error}"))?;
    let ctx = Context::at_root(init, options)?;
    let (root, cwd) = ctx.bases();
    let to = paths::existing(&root, &cwd, &args.to)?;
    policy
        .check_read(Utf8Path::new(&to))
        .map_err(|error| format!("`rename` can't read {to}: {error}"))?;
    let at = now();

    let renamed = ctx.store.update(id, |review, blobs| {
        admit(review, id, &call.conversation)?;
        renaming::record(&ctx, id, review, blobs, Asked {
            from: &args.from,
            to: &to,
            role: Role::Assistant,
            author: options.assistant.clone(),
            at,
        })
        .map_err(String::from)
    })?;

    Ok(format!(
        "Renamed {} to {} in {id}, as version {}. The review tracks the file under its new path; \
         name it by that path from here on.",
        renamed.from, renamed.to, renamed.version
    ))
}
