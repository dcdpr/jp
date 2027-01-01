//! The request and response types of the JSON HTTP API `jp review serve`
//! answers.
//!
//! The server serializes these types and a browser client deserializes the same
//! ones, so the two can't disagree on a field name or an enum variant.
//! While `jp-review` is in beta, the API, like `review.json`, changes without
//! regard for older builds.
//! The crate holds plain data, `serde` derives, and shared formatting helpers:
//! no I/O and no dependencies that prevent compiling for
//! `wasm32-unknown-unknown`.
//!
//! - [`request`] holds the bodies the server takes, and the query parameters of
//!   its `GET` endpoints.
//! - [`response`] holds what the server answers, and the vocabulary a review is
//!   described in: statuses, roles, verdicts, and how a pass ended.
//! - [`preview`] formats line-ending notes shown beneath suggestion diffs in
//!   both the terminal and browser.
//! - [`rename`] defines tracked-file rename records and resolves former file
//!   paths to their current tracked paths.
//! - [`automation`] defines the record of an automated review, and says how an
//!   ended one went.
//!
//! Identifiers travel as the text `jp review` prints: `R-1h4k2m9` for a review,
//! `R-1h4k2m9#2` for a comment, and `jp-c17629384710` for a conversation.
//! Ranges travel as `--at` writes them after the path, `42`, `42-45`, or
//! `42:5-43:18`, and as half-open UTF-8 byte offsets into one version of a
//! file.
//!
//! See `docs/rfd/140-browser-frontend-for-the-review-engine.md`.

pub mod automation;
pub mod preview;
pub mod rename;
pub mod request;
pub mod response;

pub use crate::{automation::*, preview::*, rename::*, request::*, response::*};
