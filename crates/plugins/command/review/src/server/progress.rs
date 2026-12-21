//! The routes that record how far the reviewer got, answered by
//! [`crate::api::progress`].

use std::sync::Arc;

use axum::{
    body::Bytes,
    extract::{Path, Query, State, rejection::QueryRejection},
    response::Response,
};
use jp_review_api::{AnchorRequest, ReadQuery};

use super::{Server, with_body, with_query};
use crate::api::{self, Workspace};

pub(super) async fn approve(
    State(server): State<Arc<Server>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let approve = |workspace: &Workspace, id, request: AnchorRequest| {
        api::progress::approve(&workspace.context(), id, request)
    };

    with_body(&server, &id, &body, approve).await
}

pub(super) async fn unapprove(
    State(server): State<Arc<Server>>,
    Path((id, number)): Path<(String, String)>,
) -> Response {
    let answer = async {
        let id = api::review_id(&id)?;
        let number = api::approval_number(id, &number)?;
        server
            .work(move |workspace| api::progress::unapprove(&workspace.store, id, number))
            .await
    };

    server.respond(answer.await)
}

pub(super) async fn read_until(
    State(server): State<Arc<Server>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let read = |workspace: &Workspace, id, request: AnchorRequest| {
        api::progress::read_until(&workspace.context(), id, request)
    };

    with_body(&server, &id, &body, read).await
}

pub(super) async fn unread(
    State(server): State<Arc<Server>>,
    Path(id): Path<String>,
    asked: Result<Query<ReadQuery>, QueryRejection>,
) -> Response {
    let forget = |workspace: &Workspace, id, asked: ReadQuery| {
        api::progress::unread(&workspace.store, id, &asked)
    };

    with_query(&server, &id, asked, forget).await
}
