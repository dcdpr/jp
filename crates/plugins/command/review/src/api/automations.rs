//! What the API says of automated reviews: the request that starts one, what a
//! request to stop names, and the one running on a review as `GET
//! /api/reviews/{id}` reports it.

use chrono::{DateTime, Utc};
use jp_review_api::{Automating, AutomationRequest, StopRequest, Upcoming};

use super::ApiError;
use crate::{automate, model::Review, running::Target, submit::Run};

/// The automated review `request` asks for.
///
/// It names settings alone: a request naming configurations would run whatever
/// any caller reaching the port asked for.
pub(crate) fn automation_request(request: AutomationRequest) -> automate::Request {
    automate::Request::new(
        request.profile,
        request.max_rounds,
        request.escalate,
        request.message,
    )
}

/// What `request` names to stop: a pass, a delegated review, or an automated
/// review, or whatever runs when it names none.
pub(crate) fn stop_target(request: &StopRequest) -> Result<Option<Target>, ApiError> {
    match (request.pass, request.delegation, request.automation) {
        (None, None, None) => Ok(None),
        (Some(pass), None, None) => Ok(Some(Target::Run(Run::Pass(pass)))),
        (None, Some(delegation), None) => Ok(Some(Target::Run(Run::Delegation(delegation)))),
        (None, None, Some(automation)) => Ok(Some(Target::Automation(automation))),
        _ => Err(ApiError::invalid(
            "Name one thing to stop: a pass, a delegated review, or an automated review.",
        )),
    }
}

/// The automated review running on `review`, stoppable when it is `here`, the
/// one this server drives, with the run it waits to start as the clock stands
/// at `at`.
pub(super) fn automating(
    review: &Review,
    here: Option<u32>,
    at: DateTime<Utc>,
) -> Option<Automating> {
    let found = review.automations.running()?;
    let next = found.next.map(|next| Upcoming {
        round: next.round,
        kind: next.kind,
        number: review.upcoming(next.kind),
        in_secs: u64::try_from((next.at - at).num_seconds()).unwrap_or(0),
    });

    Some(Automating {
        number: found.number,
        stoppable: here == Some(found.number),
        next,
    })
}
