//! HTTP API helpers for listing available workspace checkouts and mapping
//! checkout ownership to response types.
//!
//! Checkouts are identified by an opaque key and displayed by directory name;
//! no API response exposes filesystem paths.

use axum::http::StatusCode;
use jp_review_api::{Checkout as CheckoutView, CheckoutListing, ListedCheckout};

use super::{ApiError, Reply, Workspace};
use crate::checkout::{self, Checkouts, LiveCheckout, Owner};

impl From<checkout::Error> for ApiError {
    fn from(error: checkout::Error) -> Self {
        match error {
            checkout::Error::Elsewhere(message) => Self::conflict(message),
            checkout::Error::Failed(message) => message.into(),
        }
    }
}

/// `GET /api/checkouts`: list all workspace checkouts available for starting a
/// review.
pub(crate) fn list(workspace: &Workspace) -> Result<Reply, ApiError> {
    let here = &workspace.checkouts.here().checkout.key;
    let checkouts = workspace
        .checkouts
        .list()?
        .into_iter()
        .map(|live| ListedCheckout {
            here: live.checkout.key == *here,
            key: live.checkout.key,
            name: live.checkout.name,
        })
        .collect();

    Reply::new(StatusCode::OK, &CheckoutListing { checkouts })
}

/// Resolve the target checkout for `POST /api/reviews`, defaulting to the
/// server's checkout when `key` is `None`.
///
/// Returns an error if the target checkout directory no longer exists on disk
/// (for example, if the server's own checkout was removed while the server is
/// running).
pub(super) fn target(
    checkouts: &Checkouts<'_>,
    key: Option<&str>,
) -> Result<LiveCheckout, ApiError> {
    let target = match key {
        None => checkouts.here().clone(),
        Some(key) => checkouts.resolve(key)?.ok_or_else(|| {
            ApiError::invalid(format!(
                "Unknown checkout `{key}`. List available checkouts with `GET /api/checkouts`."
            ))
        })?,
    };
    if !target.root.is_dir() {
        return Err(ApiError::conflict(format!(
            "Checkout `{}` no longer exists. Start the review in another checkout.",
            target.checkout.name
        )));
    }

    Ok(target)
}

/// Convert checkout ownership into an API [`CheckoutView`], or `None` when the
/// review does not record a checkout.
pub(super) fn view(checkouts: &Checkouts<'_>, owner: Owner) -> Option<CheckoutView> {
    let (name, here, removed) = match owner {
        Owner::Here => (
            checkouts.stored_checkout(checkouts.here())?.name,
            true,
            false,
        ),
        Owner::Unrecorded => return None,
        Owner::Elsewhere(live) => (live.checkout.name, false, false),
        Owner::Removed(was) => (was.name, false, true),
    };

    Some(CheckoutView {
        name,
        here,
        removed,
    })
}
