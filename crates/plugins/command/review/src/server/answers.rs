//! HTTP routes for reviewer decisions on delegated proposals
//! ([`crate::delegation`]) and assistant suggestions ([`crate::suggestion`]).

use std::sync::Arc;

use axum::{
    Router,
    body::Bytes,
    extract::{Path, State},
    response::Response,
    routing::post,
};
use jp_review_api::{AnswerRequest, SettleRequest};

use super::{Server, comment_in, optional_body, with_comment};
use crate::{
    api::{self, Workspace},
    delegation::Answer,
};

/// Build routes for endorsing/referring/dismissing proposals and
/// applying/rejecting assistant suggestions.
pub(super) fn routes() -> Router<Arc<Server>> {
    Router::new()
        .route("/api/reviews/{id}/comments/{number}/endorse", post(endorse))
        .route("/api/reviews/{id}/comments/{number}/refer", post(refer))
        .route("/api/reviews/{id}/comments/{number}/dismiss", post(dismiss))
        .route("/api/reviews/{id}/proposals/endorse", post(endorse_all))
        .route("/api/reviews/{id}/proposals/refer", post(refer_all))
        .route("/api/reviews/{id}/proposals/dismiss", post(dismiss_all))
        .route("/api/reviews/{id}/comments/{number}/apply", post(apply))
        .route("/api/reviews/{id}/comments/{number}/reject", post(reject))
}

async fn endorse(
    State(server): State<Arc<Server>>,
    Path((id, number)): Path<(String, String)>,
    body: Bytes,
) -> Response {
    answer(&server, &id, &number, &body, Answer::Endorse).await
}

async fn refer(
    State(server): State<Arc<Server>>,
    Path((id, number)): Path<(String, String)>,
    body: Bytes,
) -> Response {
    // The `edit` flag is read from the request body in `api::answer`.
    answer(&server, &id, &number, &body, Answer::Refer { edit: false }).await
}

async fn dismiss(
    State(server): State<Arc<Server>>,
    Path((id, number)): Path<(String, String)>,
    body: Bytes,
) -> Response {
    // The `share` flag is read from the request body in `api::answer`.
    answer(&server, &id, &number, &body, Answer::Dismiss {
        share: false,
    })
    .await
}

/// Apply `answer` to the proposal identified by `id` and `number`, using the
/// optional note and the `share` and `edit` flags from `body`.
async fn answer(server: &Server, id: &str, number: &str, body: &[u8], answer: Answer) -> Response {
    let result = async {
        let comment = comment_in(id, number)?;
        let request: AnswerRequest = optional_body(body)?;
        server
            .work(move |workspace| api::answer(&workspace.context(), comment, answer, &request))
            .await
    };

    server.respond(result.await)
}

async fn endorse_all(
    State(server): State<Arc<Server>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    settle(&server, &id, &body, Answer::Endorse).await
}

async fn refer_all(
    State(server): State<Arc<Server>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    // The `edit` flag is read from the request body in `api::settle`.
    settle(&server, &id, &body, Answer::Refer { edit: false }).await
}

async fn dismiss_all(
    State(server): State<Arc<Server>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    // The `share` flag is read from the request body in `api::settle`.
    settle(&server, &id, &body, Answer::Dismiss { share: false }).await
}

/// Apply `answer` to the proposals listed in `body`, or all pending proposals
/// when none are listed, using the optional note and the `share` and `edit`
/// flags from `body`.
async fn settle(server: &Server, id: &str, body: &[u8], answer: Answer) -> Response {
    let result = async {
        let id = api::review_id(id)?;
        let request: SettleRequest = optional_body(body)?;
        server
            .work(move |workspace| api::settle(&workspace.context(), id, &request, answer))
            .await
    };

    server.respond(result.await)
}

async fn apply(
    State(server): State<Arc<Server>>,
    Path((id, number)): Path<(String, String)>,
) -> Response {
    let apply =
        |workspace: &Workspace, comment| api::apply_suggestion(&workspace.context(), comment);

    with_comment(&server, &id, &number, apply).await
}

async fn reject(
    State(server): State<Arc<Server>>,
    Path((id, number)): Path<(String, String)>,
) -> Response {
    let reject = |workspace: &Workspace, comment| api::reject_suggestion(&workspace.store, comment);

    with_comment(&server, &id, &number, reject).await
}
