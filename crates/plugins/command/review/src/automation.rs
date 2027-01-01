//! Automated reviews: rounds of a delegated review followed by a pass, which
//! run without the reviewer until a stop rule ends them.
//!
//! [`Automations`] is flattened into [`Review`] in `review.json`:
//!
//! ```json
//! "automations": [
//!   {
//!     "number": 1,
//!     "author": "Jane Doe <jane@example.com>",
//!     "created_at": "2027-01-04T10:00:00Z",
//!     "profile": "rfd",
//!     "max_rounds": 10,
//!     "escalate": true,
//!     "version": 4,
//!     "runs": [
//!       { "round": 1, "kind": "delegation", "number": 2 },
//!       { "round": 1, "kind": "pass", "number": 3 }
//!     ],
//!     "next": { "round": 2, "kind": "delegation", "at": "2027-01-04T10:06:05Z" }
//!   }
//! ]
//! ```
//!
//! A round is one delegated review, followed by one pass that sends what the
//! delegated review proposed.
//! `runs` lists each run with its round rather than pairing one delegated
//! review with one pass, so the stop rules read "the passes of a round".
//!
//! [`step`] holds the rules: given the review, it returns what the process
//! driving an automated review does next.
//! `jp review automate` ([`crate::automate`]) and `jp review serve`
//! ([`crate::running`]) both call it, and record what they do through the
//! transitions on [`Review`] here.
//! A pass or delegated review says which round started it ([`RoundRef`]) when
//! it is recorded; one recorded without, while an automated review waits, ends
//! that automated review as [`Reason::Superseded`].
//!
//! The process driving an automated review holds the review's `.automation`
//! lock ([`crate::store`]), because the `.pass` lock is free between runs.

use chrono::{DateTime, Duration, Utc};
use jp_review_api::RunKind;
// `review.json` stores these as the HTTP API writes them.
pub use jp_review_api::{Automation, AutomationEnded, AutomationRun, NextRun, Reason};
use serde::{Deserialize, Serialize};

use crate::{
    delegation::Answer,
    id::ReviewId,
    model::{Comment, Refusal, Review, Role, Status, Verdict},
    pass::{Ended, Outcome, Pass},
};

/// Why an automated review stands in the way of a change, or can't do what was
/// asked of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutomationRefusal {
    /// The automated review with this number has not ended.
    Running(u32),

    /// The automated review with this number isn't the one running, so it
    /// starts no run.
    NotRunning(u32),

    /// The comment with this number takes no `escalate`: the verdict is for a
    /// pass an automated review started, when that automated review lets the
    /// assistant escalate.
    Escalation(u32),
}

impl AutomationRefusal {
    /// The refusal as it reads to the user, about the review `id`.
    pub fn message(self, id: ReviewId) -> String {
        match self {
            Self::Running(number) => {
                format!("Automated review {number} of {id} has not ended; stop it where it runs.")
            }
            Self::NotRunning(number) => {
                format!("Automated review {number} of {id} is not running.")
            }
            Self::Escalation(number) => format!(
                "{id}#{number} can't be escalated: the verdict `escalate` is for a pass an \
                 automated review started, when that automated review lets you escalate. Reply \
                 `ask` instead."
            ),
        }
    }
}

/// A review's automated reviews.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Automations {
    /// Every automated review, in the order they were started.
    #[serde(default, rename = "automations", skip_serializing_if = "Vec::is_empty")]
    pub list: Vec<Automation>,
}

/// The round of an automated review that starts a pass or delegated review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoundRef {
    /// Automated review number.
    pub automation: u32,

    /// The round, counted from 1.
    pub round: u32,
}

/// An automated review to record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAutomation {
    pub author: String,
    pub created_at: DateTime<Utc>,
    pub profile: String,
    pub max_rounds: u32,
    pub escalate: bool,

    /// The latest version when it starts.
    pub version: u32,
}

/// What the process driving an automated review does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Run the delegated review of `round`.
    Delegate { round: u32 },

    /// Refer the proposals that wait to the assistant, with edits allowed.
    Refer,

    /// Run the pass of `round`.
    Pass { round: u32 },

    /// Record this run as the next one, and wait until it is due.
    Wait(NextRun),

    /// End the automated review for `reason`, which is about `comments`.
    Stop { reason: Reason, comments: Vec<u32> },

    /// Nothing: the automated review ended, or a run it started has not.
    Nothing,
}

impl Step {
    fn stop(reason: Reason) -> Self {
        Self::Stop {
            reason,
            comments: vec![],
        }
    }
}

impl Automations {
    /// The automated review that hasn't ended, if one hasn't.
    pub fn running(&self) -> Option<&Automation> {
        self.list.iter().find(|found| found.ended.is_none())
    }

    pub fn get(&self, number: u32) -> Option<&Automation> {
        self.list.iter().find(|found| found.number == number)
    }

    /// The automated review that started the run of `kind` numbered `number`,
    /// and the round the run belongs to.
    pub fn of(&self, kind: RunKind, number: u32) -> Option<(&Automation, u32)> {
        self.list.iter().find_map(|found| {
            let run = found
                .runs
                .iter()
                .find(|run| run.kind == kind && run.number == number)?;

            Some((found, run.round))
        })
    }

    /// Record every automated review without an end as interrupted at `at`,
    /// with `version` the latest then, returning their numbers.
    pub fn interrupt(&mut self, at: DateTime<Utc>, version: Option<u32>) -> Vec<u32> {
        let mut interrupted = vec![];
        for found in self.list.iter_mut().filter(|found| found.ended.is_none()) {
            found.next = None;
            found.ended = Some(AutomationEnded {
                reason: Reason::Interrupted,
                at,
                version,
                comments: vec![],
                error: None,
            });
            interrupted.push(found.number);
        }

        interrupted
    }

    fn running_mut(&mut self) -> Option<&mut Automation> {
        self.list.iter_mut().find(|found| found.ended.is_none())
    }
}

impl Review {
    /// Record an automated review, returning its number.
    ///
    /// Refused while a pass, a delegated review, or another automated review
    /// runs, and while proposals wait: its first pass would send them unread
    /// under the reviewer's name.
    pub fn automate(&mut self, new: NewAutomation) -> Result<u32, Refusal> {
        self.writable()?;
        self.idle()?;
        self.unautomated()?;
        let waiting = self.proposals().len();
        if waiting > 0 {
            return Err(Refusal::Proposals(waiting));
        }

        let number = self
            .automations
            .list
            .last()
            .map_or(1, |found| found.number + 1);
        self.automations.list.push(Automation {
            number,
            author: new.author,
            created_at: new.created_at,
            profile: new.profile,
            max_rounds: new.max_rounds,
            escalate: new.escalate,
            version: new.version,
            runs: vec![],
            next: None,
            ended: None,
        });

        Ok(number)
    }

    /// Refuse a change while an automated review runs.
    pub fn unautomated(&self) -> Result<(), Refusal> {
        match self.automations.running() {
            Some(found) => Err(Refusal::Automation(AutomationRefusal::Running(
                found.number,
            ))),
            None => Ok(()),
        }
    }

    /// Record `next` as the run the running automated review `number` waits to
    /// start.
    pub fn schedule(&mut self, number: u32, next: NextRun) -> Result<(), Refusal> {
        let found = self
            .automations
            .running_mut()
            .filter(|found| found.number == number)
            .ok_or(Refusal::Automation(AutomationRefusal::NotRunning(number)))?;
        found.next = Some(next);

        Ok(())
    }

    /// Refer every proposal that waits to the assistant at `at`, with edits
    /// allowed, on behalf of the running automated review `number`, returning
    /// their numbers.
    ///
    /// Each records that the automated review referred it: the reviewer has not
    /// read it.
    pub fn refer_unread(&mut self, number: u32, at: DateTime<Utc>) -> Result<Vec<u32>, Refusal> {
        self.automations
            .running()
            .filter(|found| found.number == number)
            .ok_or(Refusal::Automation(AutomationRefusal::NotRunning(number)))?;

        let referred = self.proposals();
        for &proposal in &referred {
            self.answer_proposal(proposal, Answer::Refer { edit: true }, at, None)?;
            if let Some(found) = &mut self.comment_mut(proposal)?.proposal {
                found.automation = Some(number);
            }
        }

        Ok(referred)
    }

    /// End automated review `number` at `at` for `reason`, which is about
    /// `comments`, with `error` saying why a run couldn't start; `false` when
    /// it ended already, or there is none.
    pub fn end_automation(
        &mut self,
        number: u32,
        reason: Reason,
        at: DateTime<Utc>,
        comments: Vec<u32>,
        error: Option<String>,
    ) -> bool {
        let version = self.latest().map(|latest| latest.number);
        let Some(found) = self
            .automations
            .running_mut()
            .filter(|found| found.number == number)
        else {
            return false;
        };
        found.next = None;
        found.ended = Some(AutomationEnded {
            reason,
            at,
            version,
            comments,
            error,
        });

        true
    }

    /// Refuse a run `round` starts when its automated review isn't the one
    /// running: it ended while the run was about to start.
    pub(crate) fn admits_run(&self, round: Option<RoundRef>) -> Result<(), Refusal> {
        let Some(round) = round else {
            return Ok(());
        };

        self.automations
            .running()
            .filter(|found| found.number == round.automation)
            .map(drop)
            .ok_or(Refusal::Automation(AutomationRefusal::NotRunning(
                round.automation,
            )))
    }

    /// Record the run of `kind` numbered `number`, started at `at`, with the
    /// running automated review: as a run of `round` when that automated review
    /// started it, and as what superseded it otherwise.
    pub(crate) fn note_run(
        &mut self,
        round: Option<RoundRef>,
        kind: RunKind,
        number: u32,
        at: DateTime<Utc>,
    ) {
        let Some(running) = self.automations.running().map(|found| found.number) else {
            return;
        };
        let Some(round) = round.filter(|round| round.automation == running) else {
            self.end_automation(running, Reason::Superseded, at, vec![], None);
            return;
        };
        if let Some(found) = self.automations.running_mut() {
            found.next = None;
            found.runs.push(AutomationRun {
                round: round.round,
                kind,
                number,
            });
        }
    }

    /// Whether a reply may carry the verdict `escalate`: the pass running was
    /// started by a running automated review that lets the assistant escalate.
    pub fn may_escalate(&self) -> bool {
        let Some(pass) = self.passes.running() else {
            return false;
        };

        self.automations
            .of(RunKind::Pass, pass.number)
            .is_some_and(|(found, _)| found.ended.is_none() && found.escalate)
    }

    /// The number the next run of `kind` takes when it is recorded.
    pub fn upcoming(&self, kind: RunKind) -> u32 {
        let last = match kind {
            RunKind::Pass => self.passes.list.last().map(|pass| pass.number),
            RunKind::Delegation => self.delegations.list.last().map(|found| found.number),
        };

        last.map_or(1, |last| last + 1)
    }
}

/// What the process driving automated review `number` of `review` does next, at
/// `now`, waiting `delay` before each run after the first.
///
/// The stop rules, in the order they are checked once a run ended:
///
/// - A run that ended other than `completed` ends it: as
///   [`Reason::Interrupted`] when the run lost its host, and as
///   [`Reason::RunFailed`] otherwise.
/// - After a delegated review: [`Reason::NothingProposed`] when nothing waits
///   on the assistant.
/// - After a pass: [`Reason::Escalated`], [`Reason::Unanswered`],
///   [`Reason::DeclinedTwice`], then [`Reason::MaxRounds`].
pub fn step(review: &Review, number: u32, now: DateTime<Utc>, delay: Duration) -> Step {
    let Some(found) = review
        .automations
        .get(number)
        .filter(|found| found.ended.is_none())
    else {
        return Step::Nothing;
    };
    let Some(last) = found.runs.last() else {
        return Step::Delegate { round: 1 };
    };

    match last.kind {
        RunKind::Delegation => after_delegation(review, found, *last, now, delay),
        RunKind::Pass => after_pass(review, found, *last, now, delay),
    }
}

/// The step after the delegated review `last` of `automation`.
fn after_delegation(
    review: &Review,
    automation: &Automation,
    last: AutomationRun,
    now: DateTime<Utc>,
    delay: Duration,
) -> Step {
    let ended = review
        .delegations
        .get(last.number)
        .and_then(|found| found.ended.as_ref());
    let Some(ended) = ended else {
        return Step::Nothing;
    };
    if let Some(reason) = failure(ended) {
        return Step::stop(reason);
    }
    if !review.proposals().is_empty() {
        return Step::Refer;
    }
    if !review.comments.iter().any(Comment::awaits_assistant) {
        return Step::stop(Reason::NothingProposed);
    }

    due(automation, last.round, RunKind::Pass, now, delay)
}

/// The step after the pass `last` of `automation`.
fn after_pass(
    review: &Review,
    automation: &Automation,
    last: AutomationRun,
    now: DateTime<Utc>,
    delay: Duration,
) -> Step {
    let Some(pass) = review.passes.get(last.number) else {
        return Step::Nothing;
    };
    let Some(ended) = &pass.ended else {
        return Step::Nothing;
    };
    if let Some(reason) = failure(ended) {
        return Step::stop(reason);
    }

    let escalated = escalated(review, pass.number);
    if !escalated.is_empty() {
        return Step::Stop {
            reason: Reason::Escalated,
            comments: escalated,
        };
    }
    let unanswered = unanswered(review, pass);
    if !unanswered.is_empty() {
        return Step::Stop {
            reason: Reason::Unanswered,
            comments: unanswered,
        };
    }
    if last.round > 1
        && declined(review, automation, last.round)
        && declined(review, automation, last.round - 1)
    {
        return Step::stop(Reason::DeclinedTwice);
    }
    if last.round >= automation.max_rounds {
        return Step::stop(Reason::MaxRounds);
    }

    due(automation, last.round + 1, RunKind::Delegation, now, delay)
}

/// Why a run that `ended` ends its automated review; `None` for a run that
/// completed.
fn failure(ended: &Ended) -> Option<Reason> {
    match ended.outcome {
        Outcome::Completed => None,
        Outcome::Interrupted => Some(Reason::Interrupted),
        Outcome::Stopped | Outcome::Failed => Some(Reason::RunFailed),
    }
}

/// Run the run of `kind` in `round` of `automation` when it is due at `now`, or
/// wait for it.
///
/// A run is due once the time recorded for it has come, and at once when there
/// is no `delay`.
fn due(
    automation: &Automation,
    round: u32,
    kind: RunKind,
    now: DateTime<Utc>,
    delay: Duration,
) -> Step {
    let run = match kind {
        RunKind::Pass => Step::Pass { round },
        RunKind::Delegation => Step::Delegate { round },
    };

    match automation.next {
        Some(next) if next.round == round && next.kind == kind && now >= next.at => run,
        Some(next) if next.round == round && next.kind == kind => Step::Wait(next),
        _ if delay <= Duration::zero() => run,
        _ => Step::Wait(NextRun {
            round,
            kind,
            at: now + delay,
        }),
    }
}

/// The comments the assistant replied `escalate` to during pass `pass`, by
/// number.
fn escalated(review: &Review, pass: u32) -> Vec<u32> {
    review
        .comments
        .iter()
        .filter(|comment| {
            comment.replies.iter().any(|reply| {
                reply.pass == Some(pass)
                    && reply.role == Role::Assistant
                    && reply.verdict == Some(Verdict::Escalate)
            })
        })
        .map(|comment| comment.number)
        .collect()
}

/// The comments `pass` sent that are still open without a reply the assistant
/// wrote during it, by number.
fn unanswered(review: &Review, pass: &Pass) -> Vec<u32> {
    pass.comments
        .iter()
        .filter_map(|number| review.comment(*number).ok())
        .filter(|comment| comment.status() == Status::Open)
        .filter(|comment| {
            !comment
                .replies
                .iter()
                .any(|reply| reply.pass == Some(pass.number) && reply.role == Role::Assistant)
        })
        .map(|comment| comment.number)
        .collect()
}

/// Whether the passes of `round` of `automation` carry a verdict, and every one
/// they carry is `decline`.
fn declined(review: &Review, automation: &Automation, round: u32) -> bool {
    let passes: Vec<u32> = automation
        .runs
        .iter()
        .filter(|run| run.round == round && run.kind == RunKind::Pass)
        .map(|run| run.number)
        .collect();
    let mut verdicts = review
        .comments
        .iter()
        .flat_map(|comment| &comment.replies)
        .filter(|reply| reply.role == Role::Assistant)
        .filter(|reply| reply.pass.is_some_and(|pass| passes.contains(&pass)))
        .filter_map(|reply| reply.verdict)
        .peekable();

    verdicts.peek().is_some() && verdicts.all(|verdict| verdict == Verdict::Decline)
}

#[cfg(test)]
#[path = "automation_tests.rs"]
mod tests;
