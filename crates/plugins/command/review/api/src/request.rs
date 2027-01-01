//! What the server takes: request bodies, and the query parameters of its `GET`
//! endpoints.
//!
//! A body naming a field the endpoint doesn't take is refused.

use serde::{Deserialize, Serialize};

use crate::response::Draft;

/// The body of `POST /api/reviews`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewReview {
    /// Files to review, relative to the workspace root.
    pub files: Vec<String>,

    /// What to call the review; its files when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// What a comment is on, in a request.
///
/// Without `path`, the comment is on the review as a whole; with `path` and no
/// range, on the whole file.
/// A range is given as `range` or as `bytes`, never both, and needs `path` and
/// `version`: the file it is in, and the version the caller read it in.
///
/// Also used as the request body for `POST /api/reviews/{id}/approvals`
/// (approve a range), `PUT /api/reviews/{id}/read` (record read progress
/// through the last line of the range), and `POST
/// /api/reviews/{id}/comments/{n}/move` (move a comment to the range).
/// All three endpoints require a range.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnchorRequest {
    /// The version `path` and the range are read in; the latest when absent,
    /// which only a request without a range may leave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,

    /// Lines, `42` or `42-45`, or a span from a line and column to another,
    /// `42:5-43:18`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<String>,

    /// A half-open UTF-8 byte range `[start, end)` within the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<[usize; 2]>,
}

/// The body of `POST /api/reviews/{id}/comments`: a draft comment, a
/// suggestion, or a question.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewCommentRequest {
    /// What the comment is on; the review as a whole when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<AnchorRequest>,

    /// The comment, in Markdown; a suggestion may leave it empty.
    #[serde(default)]
    pub body: String,

    /// Text to replace the anchored range with, which makes the comment a
    /// suggestion; empty to suggest deleting the range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,

    /// Whether this comment is a question for the assistant to answer without
    /// editing files.
    /// Cannot be set together with `suggestion`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub question: bool,
}

/// The body of `PATCH /api/reviews/{id}/comments/{n}`, which changes a draft
/// comment, or the body of the draft reply on a sent one.
///
/// What is absent is left as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<AnchorRequest>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,

    /// Set or clear the draft comment's question flag.
    /// Cannot be `true` when the comment has a `suggestion`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<bool>,

    /// Target draft kind (`comment` or `reply`).
    /// If the comment no longer holds this draft kind, the edit is rejected.
    /// When `None`, edits whichever draft the comment currently holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<Draft>,
}

/// The body of `POST /api/reviews/{id}/comments/{n}/replies`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplyRequest {
    /// The reply, in Markdown.
    pub body: String,
}

/// Request body for `POST /api/reviews/{id}/renames`.
///
/// Records a file move already performed in the working tree without moving
/// files on disk.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameRequest {
    /// Currently tracked path of the moved file, missing from the working tree.
    pub from: String,

    /// New path of the file, relative to the workspace root.
    pub to: String,
}

/// The body of `POST /api/reviews/{id}/passes`, which may be left out.
///
/// A pass runs under the configurations `plugins.command.review.options.cfg`
/// names, and a request can't add to them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PassRequest {
    /// The comments to send, by number; every comment waiting on the assistant
    /// when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only: Vec<u32>,

    /// A message to the assistant beside the comments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,

    /// The conversation to run the pass in, `jp-c17629384710`; the review's
    /// own, or a new one for its first pass, when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
}

/// Request body for `POST /api/reviews/{id}/delegations` (optional).
///
/// Runs under a profile configured in
/// `plugins.command.review.options.delegate.profiles`; requests cannot specify
/// arbitrary config files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DelegationRequest {
    /// Profile name to run under; uses the default profile when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,

    /// Optional message to send to the delegate alongside the files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Request body for `POST /api/reviews/{id}/automations` (optional).
///
/// Names settings, never configurations: the delegated reviews run under a
/// profile configured in `plugins.command.review.options.delegate.profiles`,
/// and the passes under `plugins.command.review.options.cfg`.
/// A setting left out takes its default from
/// `plugins.command.review.options.automate`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationRequest {
    /// Profile name the delegated reviews run under; the default profile when
    /// omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,

    /// Number of rounds to run at most.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rounds: Option<u32>,

    /// Whether the assistant may reply `escalate`, which ends the automated
    /// review and leaves the comment to the reviewer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalate: Option<bool>,

    /// Optional message to the delegate, sent with the delegated review of
    /// round 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Request body for `POST /api/reviews/{id}/proposals/endorse`, `/refer`, and
/// `/dismiss` (optional).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettleRequest {
    /// Proposal comment numbers to settle; settles all pending proposals when
    /// empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<u32>,

    /// Reviewer's note in Markdown, recorded as their reply in each proposal's
    /// thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,

    /// For dismissals, still send the proposals and note to the assistant for
    /// its opinion.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub share: bool,

    /// For referrals, let the assistant edit files for the proposals when it
    /// agrees with them, instead of only evaluating them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edit: bool,
}

/// Request body for `POST /api/reviews/{id}/comments/{n}/endorse`, `/refer`,
/// and `/dismiss` (optional).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerRequest {
    /// Reviewer's note in Markdown, recorded as their reply in the proposal's
    /// thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,

    /// For dismissals, still send the proposal and note to the assistant for
    /// its opinion.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub share: bool,

    /// For referrals, let the assistant edit files for the proposal when it
    /// agrees with it, instead of only evaluating it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edit: bool,
}

/// Request body for `POST /api/reviews/{id}/stop` (optional).
///
/// When every field is omitted, stops whichever pass or delegated review the
/// server is currently running, and ends the automated review it drives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopRequest {
    /// Pass number to stop; no-op if a different pass or delegated review is
    /// running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<u32>,

    /// Delegated review number to stop; no-op if a different pass or delegated
    /// review is running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation: Option<u32>,

    /// Automated review number to end: during a wait it ends at once, and a run
    /// it started is stopped first.
    /// No-op if the server drives a different automated review, or none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation: Option<u32>,
}

/// The query of `GET /api/reviews/{id}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetailQuery {
    /// The revision the caller holds; the review is left out of the answer
    /// unless it has changed since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,

    /// The version to place the comments in; the latest when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
}

/// The query of `GET /api/reviews/{id}/versions/{n}/file`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileQuery {
    /// The file, as the review tracks it.
    pub path: String,

    #[serde(default)]
    pub format: Format,
}

/// How the file endpoint answers with a file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// Its source alone.
    #[default]
    Text,

    /// Its source, and the file rendered as HTML.
    Html,
}

/// Query parameters for `DELETE /api/reviews/{id}/comments/{n}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WithdrawQuery {
    /// Target draft kind (`comment` or `reply`).
    /// If the comment no longer holds this draft kind, the withdrawal is
    /// rejected.
    /// When `None`, withdraws whichever draft the comment currently holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<Draft>,
}

/// The query of `DELETE /api/reviews/{id}/read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadQuery {
    /// The file, as the review tracks it.
    pub path: String,
}

/// The query of `GET /api/reviews/{id}/diff`.
///
/// Names either a pass, or the versions to compare.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffQuery {
    /// The version to compare from; the one before `to` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<u32>,

    /// The version to compare to; the latest when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<u32>,

    /// The pass whose changes to show: from the version it was sent against to
    /// the one recorded when it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<u32>,

    /// The one file to compare; every file the review tracks when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[cfg(test)]
#[path = "request_tests.rs"]
mod tests;
