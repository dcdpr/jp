//! API request parsing and response mapping for automated reviews.

use chrono::{DateTime, Utc};
use jp_review_api::{ActiveAutomation, AutomationRequest, StopRequest, UpcomingRun};

use super::ApiError;
use crate::{automate, model::Review, running::Target, submit::Run};

/// Convert an HTTP [`AutomationRequest`] into an internal
/// [`automate::Request`].
///
/// Requests specify settings only (never raw config overlays) so HTTP callers
/// cannot run arbitrary configurations.
pub(crate) fn automation_request(request: AutomationRequest) -> automate::Request {
    automate::Request::new(
        request.profile,
        request.max_rounds,
        request.escalate,
        request.message,
    )
}

/// Extract the stop target from `request`, or `None` to stop whichever run or
/// automated review is active.
pub(crate) fn stop_target(request: &StopRequest) -> Result<Option<Target>, ApiError> {
    match (request.pass, request.delegation, request.automation) {
        (None, None, None) => Ok(None),
        (Some(pass), None, None) => Ok(Some(Target::Run(Run::Pass(pass)))),
        (None, Some(delegation), None) => Ok(Some(Target::Run(Run::Delegation(delegation)))),
        (None, None, Some(automation)) => Ok(Some(Target::Automation(automation))),
        _ => Err(ApiError::invalid(
            "Specify only one target to stop: a pass, a delegated review, or an automated review.",
        )),
    }
}

/// Build the [`ActiveAutomation`] status for `GET /api/reviews/{id}` at `at`.
///
/// Marks the automated review as `stoppable` when it matches
/// `local_automation`, the automated review driven by this server.
pub(super) fn active_automation(
    review: &Review,
    local_automation: Option<u32>,
    at: DateTime<Utc>,
) -> Option<ActiveAutomation> {
    let found = review.automations.running()?;
    let next = found.next.map(|next| UpcomingRun {
        round: next.round,
        kind: next.kind,
        number: review.next_run_number(next.kind),
        in_secs: u64::try_from((next.at - at).num_seconds()).unwrap_or(0),
    });

    Some(ActiveAutomation {
        number: found.number,
        stoppable: local_automation == Some(found.number),
        next,
    })
}
