//! HTTP routes for starting automated reviews ([`crate::automation`]) and
//! stopping active runs or automated reviews ([`crate::running`]).

use std::sync::Arc;

use axum::{
    Router,
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    response::Response,
    routing::post,
};
use jp_review_api::{AutomationRequest, StopRequest, Stopping};

use super::{Server, optional_body};
use crate::{
    api::{self, ApiError, Reply, automations},
    running::Stop,
};

/// Build routes for starting automated reviews and stopping active runs.
pub(super) fn routes() -> Router<Arc<Server>> {
    Router::new()
        .route("/api/reviews/{id}/automations", post(automate))
        .route("/api/reviews/{id}/stop", post(stop))
}

async fn automate(
    State(server): State<Arc<Server>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let answer = async {
        let id = api::review_id(&id)?;
        let request: AutomationRequest = optional_body(&body)?;
        server
            .passes
            .automate(
                server.workspace(),
                id,
                automations::automation_request(request),
            )
            .await
    };

    server.respond(answer.await)
}

/// Stop the requested target, or whichever run or automated review this server
/// is driving for `id`.
///
/// Stopping an in-flight run returns `202 Accepted` immediately; stopping a
/// waiting automated review waits until the end record is written and returns
/// `200 OK`.
async fn stop(State(server): State<Arc<Server>>, Path(id): Path<String>, body: Bytes) -> Response {
    let answer = async {
        let id = api::review_id(&id)?;
        let request: StopRequest = optional_body(&body)?;
        match server
            .passes
            .stop(id, automations::stop_target(&request)?)?
        {
            Stop::Stopping(run) => {
                let (kind, number) = api::kind(run);
                Reply::new(StatusCode::ACCEPTED, &Stopping {
                    review: id.to_string(),
                    kind,
                    number,
                    stopping: true,
                })
            }
            Stop::Ending(number) => server.passes.ended(&server.workspace(), id, number).await,
            Stop::Other { running, asked } => Err(ApiError::conflict(format!(
                "{} of {id} is running, not {}; nothing was stopped.",
                running.name(),
                asked.name().to_lowercase()
            ))),
            Stop::None => {
                server
                    .work(move |workspace| api::unstoppable(&workspace.store, id))
                    .await
            }
        }
    };

    server.respond(answer.await)
}
