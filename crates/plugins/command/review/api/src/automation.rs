//! Automated reviews: rounds of a delegated review followed by a pass, which
//! run without the reviewer until a stop rule ends them.
//!
//! A **round** is one delegated review, followed by one pass that sends what
//! the delegated review proposed.
//! [`Automation`] records an automated review's settings, the runs it started,
//! the run it waits to start, and why it ended ([`Reason`]).
//! [`Automation::summary`] says how an ended one went, for the terminal and the
//! browser alike.

use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::response::RunKind;

/// An automated review, stored in `review.json` and returned in review detail
/// responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Automation {
    pub number: u32,

    /// Reviewer who started the automated review.
    pub author: String,
    pub created_at: DateTime<Utc>,

    /// Profile its delegated reviews run under.
    pub profile: String,

    /// Number of rounds it runs at most.
    pub max_rounds: u32,

    /// Whether the assistant may reply `escalate` in its passes.
    pub escalate: bool,

    /// Latest version when it started.
    pub version: u32,

    /// Every pass and delegated review it started, in the order they started.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<AutomationRun>,

    /// The run it waits to start; `None` while a run is running, and once it
    /// ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<NextRun>,

    /// Why it ended; `None` while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<AutomationEnded>,
}

/// A pass or delegated review an automated review started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationRun {
    /// The round the run belongs to, counted from 1.
    pub round: u32,
    pub kind: RunKind,

    /// Pass or delegated review number.
    pub number: u32,
}

/// The run an automated review waits to start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextRun {
    pub round: u32,
    pub kind: RunKind,

    /// When the run starts.
    pub at: DateTime<Utc>,
}

/// How an automated review ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationEnded {
    pub reason: Reason,
    pub at: DateTime<Utc>,

    /// Latest version when it ended; absent when that isn't known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,

    /// The comments the reason is about, by number: the escalated ones for
    /// [`Reason::Escalated`], and the ones left without a reply for
    /// [`Reason::Unanswered`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<u32>,

    /// Why a run couldn't start, for [`Reason::RunFailed`]; a run that started
    /// records its own error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Why an automated review ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// A delegated review proposed nothing, and nothing waited on the
    /// assistant.
    NothingProposed,

    /// Every verdict in the passes of two rounds in a row was `decline`.
    DeclinedTwice,

    /// The last allowed round ended.
    MaxRounds,

    /// The assistant replied `escalate` to a comment.
    Escalated,

    /// The reviewer cancelled a wait, or stopped a run it started.
    Cancelled,

    /// A pass or delegated review it did not start was recorded.
    Superseded,

    /// A run ended other than `completed`, or couldn't start.
    RunFailed,

    /// A pass left a comment it sent without a reply.
    Unanswered,

    /// The process driving it exited, or shut down.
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
            Self::Superseded => "superseded",
            Self::RunFailed => "run_failed",
            Self::Unanswered => "unanswered",
            Self::Interrupted => "interrupted",
        })
    }
}

impl AutomationRun {
    /// What the run is called in the middle of a sentence: `pass 3`, or
    /// `delegated review 2`.
    #[must_use]
    pub fn name(&self) -> String {
        run_name(self.kind, self.number)
    }
}

/// What a run of `kind` numbered `number` is called in the middle of a
/// sentence: `pass 3`, or `delegated review 2`.
#[must_use]
pub fn run_name(kind: RunKind, number: u32) -> String {
    match kind {
        RunKind::Pass => format!("pass {number}"),
        RunKind::Delegation => format!("delegated review {number}"),
    }
}

impl Automation {
    /// The number of rounds it started.
    #[must_use]
    pub fn rounds(&self) -> u32 {
        self.runs.iter().map(|run| run.round).max().unwrap_or(0)
    }

    /// The versions it changed the files between: the one it started with, and
    /// the latest when it ended.
    ///
    /// `None` while it runs, and when the version it ended with isn't known.
    #[must_use]
    pub fn span(&self) -> Option<[u32; 2]> {
        let to = self.ended.as_ref()?.version?;

        Some([self.version, to])
    }

    /// The latest run of `kind` it started.
    fn latest(&self, kind: RunKind) -> Option<&AutomationRun> {
        self.runs.iter().rev().find(|run| run.kind == kind)
    }

    /// How it went, once it ended: `Automated review 1 ended after 2 rounds:
    /// delegated review 3 proposed nothing.`
    #[must_use]
    pub fn summary(&self) -> Option<String> {
        let why = self.why()?;
        let rounds = match self.rounds() {
            1 => "1 round".to_owned(),
            rounds => format!("{rounds} rounds"),
        };

        Some(format!(
            "Automated review {} ended after {rounds}: {why}.",
            self.number
        ))
    }

    /// Why it ended, as the end of a sentence without its period: `delegated
    /// review 3 proposed nothing`; `None` while it runs.
    #[must_use]
    pub fn why(&self) -> Option<String> {
        let ended = self.ended.as_ref()?;
        let last = self.runs.last().map(AutomationRun::name);
        let pass = self.latest(RunKind::Pass).map(AutomationRun::name);
        let delegation = self.latest(RunKind::Delegation).map(AutomationRun::name);
        let comments = numbered(&ended.comments);

        Some(match ended.reason {
            Reason::NothingProposed => format!(
                "{} proposed nothing",
                delegation.unwrap_or_else(|| "the delegated review".to_owned())
            ),
            Reason::DeclinedTwice => {
                "the assistant declined every comment two rounds in a row".to_owned()
            }
            Reason::MaxRounds => match self.max_rounds {
                1 => "it reached its limit of 1 round".to_owned(),
                max => format!("it reached its limit of {max} rounds"),
            },
            Reason::Escalated => format!("the assistant escalated {comments} to the reviewer"),
            Reason::Cancelled => "the reviewer stopped it".to_owned(),
            Reason::Superseded => {
                "a pass or delegated review it did not start was recorded".to_owned()
            }
            Reason::RunFailed => match (&ended.error, last) {
                (Some(error), _) => format!("a run couldn't start: {error}"),
                (None, Some(run)) => format!("{run} didn't complete"),
                (None, None) => "a run didn't complete".to_owned(),
            },
            Reason::Unanswered => format!(
                "{} left {comments} without a reply",
                pass.unwrap_or_else(|| "a pass".to_owned())
            ),
            Reason::Interrupted => "the process running it exited".to_owned(),
        })
    }
}

/// Comment `numbers` as a sentence names them: `#4`, `#4 and #5`, or `#4, #5,
/// and #6`; `a comment` when there are none.
fn numbered(numbers: &[u32]) -> String {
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
