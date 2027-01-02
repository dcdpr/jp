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
    store::now,
};

/// `POST /api/reviews/{id}/renames`: record that tracked file `request.from`
/// moved to `request.to` in the review's checkout and snapshot that checkout's
/// working tree as a new version.
///
/// Both paths are relative to the checkout root.
pub(crate) fn rename(
    ctx: &Context<'_>,
    id: ReviewId,
    request: &RenameRequest,
) -> Result<Reply, ApiError> {
    exists(&ctx.store, id)?;
    let author = author::resolve(&ctx.root, ctx.config)?;
    let at = now();
    let checkout_root = ctx.checkout_root(id)?;

    let renamed = ctx.store.update(id, |review, blobs| {
        renaming::record(ctx, id, review, blobs, RenameParams {
            from: &request.from,
            to: &request.to,
            checkout_root: &checkout_root,
            role: Role::Reviewer,
            author,
            at,
        })
        .map_err(ApiError::from)
    })?;

    Reply::new(StatusCode::CREATED, &renamed)
}
