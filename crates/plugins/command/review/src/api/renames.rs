//! HTTP handler for recording tracked-file renames.

use axum::http::StatusCode;
use doc::author;
use jp_review_api::RenameRequest;

use super::{ApiError, Reply, exists};
use crate::{
    cmd::Context,
    id::ReviewId,
    model::Role,
    renaming::{self, RenameParams},
    store::{Actor, now},
};

/// `POST /api/reviews/{id}/renames`: record that tracked file `request.from`
/// moved to `request.to` and snapshot the working tree as a new version.
///
/// Both paths are relative to the workspace root.
pub(crate) fn rename(
    ctx: &Context<'_>,
    id: ReviewId,
    request: &RenameRequest,
) -> Result<Reply, ApiError> {
    exists(&ctx.store, id)?;
    let author = author::resolve(&ctx.root, ctx.config)?;
    let at = now();

    let renamed = ctx.store.update(id, Actor::Reviewer, |review, blobs| {
        renaming::record(ctx, id, review, blobs, RenameParams {
            from: &request.from,
            to: &request.to,
            role: Role::Reviewer,
            author,
            at,
        })
        .map_err(ApiError::from)
    })?;

    Reply::new(StatusCode::CREATED, &renamed)
}
