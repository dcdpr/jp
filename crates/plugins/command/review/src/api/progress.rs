//! Endpoints for recording review progress: passage approvals and read
//! positions.

use axum::http::StatusCode;
use doc::author;
use jp_review_api::{AnchorRequest, ReadQuery, Unapproved, Unread};

use super::{ApiError, Reply, anchor, exists, tracked};
use crate::{
    anchor::Target,
    cmd::Context,
    id::ReviewId,
    progress::ReadUntil,
    reading,
    store::{Actor, Store, now},
};

/// `POST /api/reviews/{id}/approvals`: approve the range in `request`.
pub(crate) fn approve(
    ctx: &Context<'_>,
    id: ReviewId,
    request: AnchorRequest,
) -> Result<Reply, ApiError> {
    exists(&ctx.store, id)?;
    let author = author::resolve(&ctx.root, ctx.config)?;
    let at = now();

    let number = ctx.store.update(id, Actor::Reviewer, |review, blobs| {
        review
            .writable()
            .map_err(|refusal| ApiError::refused(id, &refusal))?;
        let anchor = anchor(id, review, blobs, request)?;
        review
            .progress
            .approve(anchor, author, at)
            .map_err(|refusal| ApiError::refused(id, &refusal))
    })?;
    let (approval, _) = reading::approval(&ctx.store, id, number)?;

    Reply::new(StatusCode::CREATED, &approval)
}

/// `DELETE /api/reviews/{id}/approvals/{n}`: remove an approval.
pub(crate) fn unapprove(store: &Store, id: ReviewId, number: u32) -> Result<Reply, ApiError> {
    exists(store, id)?;
    store.update(id, Actor::Reviewer, |review, _| {
        review
            .writable()
            .and_then(|()| review.progress.unapprove(number))
            .map_err(|refusal| ApiError::refused(id, &refusal))
    })?;

    Reply::new(StatusCode::OK, &Unapproved {
        review: id.to_string(),
        approval: number,
    })
}

/// `PUT /api/reviews/{id}/read`: record that the file in `request` was read
/// through the last line of its range.
pub(crate) fn read_until(
    ctx: &Context<'_>,
    id: ReviewId,
    request: AnchorRequest,
) -> Result<Reply, ApiError> {
    exists(&ctx.store, id)?;
    let author = author::resolve(&ctx.root, ctx.config)?;
    let at = now();

    let path = ctx.store.update(id, Actor::Reviewer, |review, blobs| {
        review
            .writable()
            .map_err(|refusal| ApiError::refused(id, &refusal))?;
        let anchor = anchor(id, review, blobs, request)?;
        let Target::Range(path, range) = anchor.target else {
            return Err(ApiError::invalid(
                "Name the last line read, as a range in `path`.",
            ));
        };
        review.progress.read(path.clone(), ReadUntil {
            version: anchor.version,
            line: range.last_line(),
            author,
            created_at: at,
        });

        Ok(path)
    })?;
    let (read, _) = reading::read(&ctx.store, id, &path)?;

    Reply::new(StatusCode::OK, &read)
}

/// `DELETE /api/reviews/{id}/read`: clear the read position for `query.path`.
pub(crate) fn unread(store: &Store, id: ReviewId, query: &ReadQuery) -> Result<Reply, ApiError> {
    exists(store, id)?;
    let (path, cleared) = store.update(id, Actor::Reviewer, |review, _| {
        let path = tracked(id, review, &query.path)?.to_owned();
        review
            .writable()
            .map_err(|refusal| ApiError::refused(id, &refusal))?;
        let cleared = review.progress.unread(&path);

        Ok::<_, ApiError>((path, cleared))
    })?;

    Reply::new(StatusCode::OK, &Unread {
        review: id.to_string(),
        path,
        cleared,
    })
}
