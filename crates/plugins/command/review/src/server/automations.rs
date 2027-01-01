//! HTTP routes that start an automated review ([`crate::automation`]), and stop
//! what the server runs for a review: a pass, a delegated review, or the
//! automated review it drives ([`crate::running`]).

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

/// Build the routes for starting an automated review and for stopping.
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

/// Stop what the request names, or whatever the server runs for the review.
///
/// A run asked to stop is answered at once, and records how it ended later; an
/// automated review that waits is answered once its end is recorded.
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
