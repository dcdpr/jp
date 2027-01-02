//! Automated review records and completion summaries.
//!
//! An automated review runs rounds of one delegated review followed by one pass
//! without waiting on the reviewer between rounds, until a stop rule ends it.
//! [`Automation`] records the settings, started runs, scheduled next run, and
//! end reason ([`Reason`]).
//! [`Automation::summary`] formats the end summary for both the terminal and
//! the browser.

use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::response::RunKind;

/// An automated review record, stored in `review.json` and returned in review
/// detail responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Automation {
    pub number: u32,

    /// Reviewer who started the automated review.
    pub author: String,
    pub created_at: DateTime<Utc>,

    /// Delegated review profile name.
    pub profile: String,

    /// Maximum number of rounds.
    pub max_rounds: u32,

    /// Whether the assistant may reply with `escalate` during passes.
    pub escalate: bool,

    /// Latest file version when the automated review started.
    pub version: u32,

    /// Passes and delegated reviews started by this automated review, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<AutomationRun>,

    /// Scheduled next run; `None` while a run is active or after the automated
    /// review ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<NextRun>,

    /// Reason the automated review ends with once its active run finishes; set
    /// when the reviewer changes the review during that run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ending: Option<Reason>,

    /// End record; `None` while the automated review is active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<AutomationEnded>,
}

/// A pass or delegated review started by an automated review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationRun {
    /// 1-based round number.
    pub round: u32,
    pub kind: RunKind,

    /// Pass or delegated review number.
    pub number: u32,
}

/// The next run scheduled for an automated review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextRun {
    pub round: u32,
    pub kind: RunKind,

    /// Scheduled start time.
    pub at: DateTime<Utc>,
}

/// End state of an automated review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationEnded {
    pub reason: Reason,
    pub at: DateTime<Utc>,

    /// Latest file version when the automated review ended, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,

    /// Comment numbers associated with `reason`: escalated comments for
    /// [`Reason::Escalated`], or unanswered comments for
    /// [`Reason::Unanswered`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<u32>,

    /// Failure message when a run could not start ([`Reason::RunFailed`]) or
    /// the automated review could not continue ([`Reason::Interrupted`]); runs
    /// that started record their own error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Why an automated review ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// A delegated review proposed no comments, and no comments awaited the
    /// assistant.
    NothingProposed,

    /// Every assistant verdict in two consecutive rounds was `decline`.
    DeclinedTwice,

    /// The automated review completed its maximum number of rounds.
    MaxRounds,

    /// The assistant replied `escalate` to a comment.
    Escalated,

    /// The reviewer cancelled a countdown or stopped an active run.
    Cancelled,

    /// The reviewer changed the review: any write of theirs other than stopping
    /// the automated review.
    TakenOver,

    /// A run did not complete or could not start.
    RunFailed,

    /// A pass left at least one sent comment without an assistant reply.
    Unanswered,

    /// The driving process exited or shut down.
    Interrupted,
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::NothingProposed => "nothing_proposed",
            Self::DeclinedTwice => "declined_twice",
            Self::MaxRounds => "max_rounds",
            Self::Escalated => "escalated",
            Self::Cancelled => "cancelled",
            Self::TakenOver => "taken_over",
            Self::RunFailed => "run_failed",
            Self::Unanswered => "unanswered",
            Self::Interrupted => "interrupted",
        })
    }
}

impl AutomationRun {
    /// Lowercase display name for this run (e.g. `pass 3` or `delegated review
    /// 2`).
    #[must_use]
    pub fn name(&self) -> String {
        run_name(self.kind, self.number)
    }
}

/// Lowercase display name for a run (e.g. `pass 3` or `delegated review 2`).
#[must_use]
pub fn run_name(kind: RunKind, number: u32) -> String {
    match kind {
        RunKind::Pass => format!("pass {number}"),
        RunKind::Delegation => format!("delegated review {number}"),
    }
}

impl Automation {
    /// Number of rounds started by this automated review.
    #[must_use]
    pub fn rounds(&self) -> u32 {
        self.runs.iter().map(|run| run.round).max().unwrap_or(0)
    }

    /// Version range `[start, end]` spanning this automated review, or `None`
    /// while active or if the end version is unknown.
    #[must_use]
    pub fn span(&self) -> Option<[u32; 2]> {
        let to = self.ended.as_ref()?.version?;

        Some([self.version, to])
    }

    /// Most recent run of `kind` started by this automated review.
    fn latest(&self, kind: RunKind) -> Option<&AutomationRun> {
        self.runs.iter().rev().find(|run| run.kind == kind)
    }

    /// Human-readable summary of how this automated review ended (e.g.
    /// `Automated review 1 ended after 2 rounds: delegated review 3 proposed
    /// nothing.`), or `None` while active.
    #[must_use]
    pub fn summary(&self) -> Option<String> {
        let reason = self.end_reason_phrase()?;
        let rounds = match self.rounds() {
            1 => "1 round".to_owned(),
            rounds => format!("{rounds} rounds"),
        };

        Some(format!(
            "Automated review {} ended after {rounds}: {reason}.",
            self.number
        ))
    }

    /// End reason formatted as a trailing clause without a trailing period
    /// (e.g. `delegated review 3 proposed nothing`), or `None` while active.
    #[must_use]
    pub fn end_reason_phrase(&self) -> Option<String> {
        let ended = self.ended.as_ref()?;
        let last = self.runs.last().map(AutomationRun::name);
        let pass = self.latest(RunKind::Pass).map(AutomationRun::name);
        let delegation = self.latest(RunKind::Delegation).map(AutomationRun::name);
        let comments = format_comment_numbers(&ended.comments);

        Some(match ended.reason {
            Reason::NothingProposed => format!(
                "{} proposed nothing",
                delegation.unwrap_or_else(|| "the delegated review".to_owned())
            ),
            Reason::DeclinedTwice => {
                "the assistant declined every comment two rounds in a row".to_owned()
            }
            Reason::MaxRounds => match self.max_rounds {
                1 => "reached the limit of 1 round".to_owned(),
                max => format!("reached the limit of {max} rounds"),
            },
            Reason::Escalated => format!("the assistant escalated {comments} to the reviewer"),
            Reason::Cancelled => "stopped by the reviewer".to_owned(),
            Reason::TakenOver => "the reviewer took over".to_owned(),
            Reason::RunFailed => match (&ended.error, last) {
                (Some(error), _) => format!("failed to start a run: {error}"),
                (None, Some(run)) => format!("{run} did not complete"),
                (None, None) => "a run did not complete".to_owned(),
            },
            Reason::Unanswered => format!(
                "{} left {comments} without a reply",
                pass.unwrap_or_else(|| "a pass".to_owned())
            ),
            Reason::Interrupted => match &ended.error {
                Some(error) => format!("interrupted: {error}"),
                None => "the driving process exited".to_owned(),
            },
        })
    }
}

/// Format comment `numbers` as a prose list (`#4`, `#4 and #5`, `#4, #5, and
/// #6`), or `a comment` when empty.
fn format_comment_numbers(numbers: &[u32]) -> String {
    let named: Vec<String> = numbers.iter().map(|number| format!("#{number}")).collect();
    match named.as_slice() {
        [] => "a comment".to_owned(),
        [only] => only.clone(),
        [first, second] => format!("{first} and {second}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
#[path = "automation_tests.rs"]
mod tests;
