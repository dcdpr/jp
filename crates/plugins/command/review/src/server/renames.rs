//! The HTTP route recording that a tracked file moved, handled by
//! [`crate::api::renames`].

use std::sync::Arc;

use axum::{
    body::Bytes,
    extract::{Path, State},
    response::Response,
};
use jp_review_api::RenameRequest;

use super::{Server, with_body};
use crate::api::{self, Workspace};

pub(super) async fn rename(
    State(server): State<Arc<Server>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let rename = |workspace: &Workspace, id, request: RenameRequest| {
        api::renames::rename(&workspace.context(), id, &request)
    };

    with_body(&server, &id, &body, rename).await
}
