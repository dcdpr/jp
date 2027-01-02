//! Automated review state machine and model transitions.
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
//! Each round consists of one delegated review followed by one pass that sends
//! its referred proposals.
//! `runs` records each run with its round number rather than pairing one
//! delegated review with one pass, so stop rules inspect all passes in a round.
//!
//! [`step`] implements the stop rules and returns the next action for the
//! driving process.
//! Both `jp review automate` ([`crate::automate`]) and `jp review serve`
//! ([`crate::running`]) call [`step`] and record transitions through the
//! methods on [`Review`].
//! A pass or delegated review records its [`RoundRef`] when started by an
//! automated review.
//!
//! Any reviewer write ends an active automated review as [`Reason::TakenOver`]
//! ([`Review::take_over`]), applied by [`crate::store`] before every reviewer
//! mutation.
//! When an automated review ends, any proposals it referred that were not sent
//! in a pass revert to pending proposals for the reviewer to answer.
//!
//! The driving process holds the review `.automation` lock ([`crate::store`])
//! for the entire automated review, because the `.pass` lock is released
//! between runs.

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

/// Refusal caused by automated review state or escalation rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutomationRefusal {
    /// Automated review with this number is still active.
    Running(u32),

    /// Automated review with this number is not active and cannot start a run.
    NotRunning(u32),

    /// Comment with this number cannot use `escalate` because no active
    /// automated review pass with escalation enabled is running.
    Escalation(u32),
}

impl AutomationRefusal {
    /// Format this refusal for display to the user.
    pub fn message(self, id: ReviewId) -> String {
        match self {
            Self::Running(number) => {
                format!("Automated review {number} of {id} has not ended; stop it where it runs.")
            }
            Self::NotRunning(number) => {
                format!("Automated review {number} of {id} is not running.")
            }
            Self::Escalation(number) => format!(
                "{id}#{number} cannot be escalated: the verdict `escalate` is only allowed in an \
                 automated review pass with escalation enabled. Reply `ask` instead."
            ),
        }
    }
}

/// Automated reviews recorded on a review.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Automations {
    /// Automated reviews in start order.
    #[serde(default, rename = "automations", skip_serializing_if = "Vec::is_empty")]
    pub list: Vec<Automation>,
}

/// Identifies the automated review and 1-based round that started a pass or
/// delegated review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoundRef {
    pub automation: u32,
    pub round: u32,
}

/// Parameters for recording a new automated review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAutomation {
    pub author: String,
    pub created_at: DateTime<Utc>,
    pub profile: String,
    pub max_rounds: u32,
    pub escalate: bool,

    /// Latest file version when the automated review starts.
    pub version: u32,
}

/// Next action for the process driving an automated review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Run the delegated review for `round`.
    Delegate { round: u32 },

    /// Refer all pending proposals to the assistant with edits allowed.
    Refer,

    /// Run the pass for `round`.
    Pass { round: u32 },

    /// Record this scheduled run and wait until `NextRun::at`.
    Wait(NextRun),

    /// End the automated review with `reason` and its associated `comments`.
    Stop { reason: Reason, comments: Vec<u32> },

    /// No action needed: the automated review has ended, or its current run is
    /// still active.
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
    /// Return the currently active automated review, if any.
    pub fn running(&self) -> Option<&Automation> {
        self.list.iter().find(|found| found.ended.is_none())
    }

    pub fn get(&self, number: u32) -> Option<&Automation> {
        self.list.iter().find(|found| found.number == number)
    }

    /// Return the automated review that started the given run and its round
    /// number.
    pub fn for_run(&self, kind: RunKind, number: u32) -> Option<(&Automation, u32)> {
        self.list.iter().find_map(|found| {
            let run = found
                .runs
                .iter()
                .find(|run| run.kind == kind && run.number == number)?;

            Some((found, run.round))
        })
    }

    fn running_mut(&mut self) -> Option<&mut Automation> {
        self.list.iter_mut().find(|found| found.ended.is_none())
    }
}

impl Review {
    /// Record a new automated review and return its number.
    ///
    /// Refused while a pass, delegated review, or another automated review is
    /// running.
    /// Any pending proposals are referred alongside round 1's delegated review.
    pub fn automate(&mut self, new: NewAutomation) -> Result<u32, Refusal> {
        self.writable()?;
        self.idle()?;
        self.unautomated()?;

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
            ending: None,
            ended: None,
        });

        Ok(number)
    }

    /// Record a reviewer write at `at`, ending an active automated review as
    /// [`Reason::TakenOver`].
    ///
    /// If a run started by the automated review is in flight, marks it to end
    /// once that run records its outcome ([`step`]).
    pub fn take_over(&mut self, at: DateTime<Utc>) {
        let Some(number) = self.automations.running().map(|found| found.number) else {
            return;
        };
        if !self.run_in_flight(number) {
            self.end_automation(number, Reason::TakenOver, at, vec![], None);
            return;
        }
        if let Some(found) = self.automations.running_mut() {
            found.ending.get_or_insert(Reason::TakenOver);
        }
    }

    /// Mark every unfinished automated review as [`Reason::Interrupted`] at
    /// `at`, returning their numbers.
    pub fn interrupt_automations(&mut self, at: DateTime<Utc>) -> Vec<u32> {
        let unfinished: Vec<u32> = self
            .automations
            .list
            .iter()
            .filter(|found| found.ended.is_none())
            .map(|found| found.number)
            .collect();
        for &number in &unfinished {
            self.end_automation(number, Reason::Interrupted, at, vec![], None);
        }

        unfinished
    }

    /// Return whether the most recent run started by automated review `number`
    /// has not yet recorded an outcome.
    fn run_in_flight(&self, number: u32) -> bool {
        let last = self
            .automations
            .get(number)
            .and_then(|found| found.runs.last());

        last.is_some_and(|run| match run.kind {
            RunKind::Pass => self
                .passes
                .get(run.number)
                .is_some_and(|pass| pass.ended.is_none()),
            RunKind::Delegation => self
                .delegations
                .get(run.number)
                .is_some_and(|found| found.ended.is_none()),
        })
    }

    /// Revert proposals referred by automated review `number` that were not
    /// sent in a pass back to pending proposals.
    fn return_unsent_referrals(&mut self, number: u32) {
        for comment in &mut self.comments {
            if comment.status() != Status::Draft {
                continue;
            }
            let referred = comment
                .proposal
                .as_mut()
                .filter(|proposal| proposal.automation == Some(number));
            if let Some(proposal) = referred {
                proposal.referred_at = None;
                proposal.edit = false;
                proposal.automation = None;
            }
        }
    }

    /// Return an error if an automated review is currently active.
    pub fn unautomated(&self) -> Result<(), Refusal> {
        match self.automations.running() {
            Some(found) => Err(Refusal::Automation(AutomationRefusal::Running(
                found.number,
            ))),
            None => Ok(()),
        }
    }

    /// Record `next` as the scheduled next run for active automated review
    /// `number`.
    pub fn schedule(&mut self, number: u32, next: NextRun) -> Result<(), Refusal> {
        let found = self
            .automations
            .running_mut()
            .filter(|found| found.number == number)
            .ok_or(Refusal::Automation(AutomationRefusal::NotRunning(number)))?;
        found.next = Some(next);

        Ok(())
    }

    /// Refer all pending proposals to the assistant at `at`, with edits
    /// allowed, on behalf of active automated review `number`, returning their
    /// comment numbers.
    ///
    /// Each proposal records `automation = Some(number)` to indicate the
    /// reviewer did not answer it.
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

    /// End active automated review `number` at `at` with `reason`, associated
    /// `comments`, and optional startup `error`.
    ///
    /// Reverts any proposals referred by this automated review that were not
    /// sent in a pass back to pending proposals.
    /// Returns `false` if the automated review does not exist or has already
    /// ended.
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
        found.ending = None;
        found.ended = Some(AutomationEnded {
            reason,
            at,
            version,
            comments,
            error,
        });
        self.return_unsent_referrals(number);

        true
    }

    /// Verify that `round`'s automated review is still active before recording
    /// a run on its behalf.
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

    /// Associate a newly recorded run with the active automated review, or end
    /// the automated review as [`Reason::TakenOver`] if the run came from
    /// outside it.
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
            self.end_automation(running, Reason::TakenOver, at, vec![], None);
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

    /// Return whether an assistant reply may use the `escalate` verdict.
    ///
    /// True only when the active pass belongs to an active automated review
    /// with `escalate` enabled.
    pub fn may_escalate(&self) -> bool {
        let Some(pass) = self.passes.running() else {
            return false;
        };

        self.automations
            .for_run(RunKind::Pass, pass.number)
            .is_some_and(|(found, _)| found.ended.is_none() && found.escalate)
    }

    /// Return the next sequential number that will be assigned to a new run of
    /// `kind`.
    pub fn next_run_number(&self, kind: RunKind) -> u32 {
        let last = match kind {
            RunKind::Pass => self.passes.list.last().map(|pass| pass.number),
            RunKind::Delegation => self.delegations.list.last().map(|found| found.number),
        };

        last.map_or(1, |last| last + 1)
    }
}

/// Determine the next [`Step`] for automated review `number` at `now`, waiting
/// `delay` before each run after the first.
///
/// Stop rules are evaluated in this order after a run ends:
///
/// - Any non-`completed` outcome ends the automated review:
///   [`Reason::Interrupted`] if the run was interrupted, or
///   [`Reason::RunFailed`] otherwise.
/// - A pending end reason recorded while the run was in flight
///   ([`Review::take_over`]); changes between runs end the automated review
///   immediately.
/// - After a delegated review: [`Reason::NothingProposed`] when no comments
///   await the assistant.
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

/// Compute the next step after delegated review `last` finishes.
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
    if let Some(reason) = failure_reason(ended).or(automation.ending) {
        return Step::stop(reason);
    }
    if !review.proposals().is_empty() {
        return Step::Refer;
    }
    if !review.comments.iter().any(Comment::awaits_assistant) {
        return Step::stop(Reason::NothingProposed);
    }

    schedule_or_run(automation, last.round, RunKind::Pass, now, delay)
}

/// Compute the next step after pass `last` finishes.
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
    if let Some(reason) = failure_reason(ended).or(automation.ending) {
        return Step::stop(reason);
    }

    let escalated = escalated_comments(review, pass.number);
    if !escalated.is_empty() {
        return Step::Stop {
            reason: Reason::Escalated,
            comments: escalated,
        };
    }
    let unanswered = unanswered_comments(review, pass);
    if !unanswered.is_empty() {
        return Step::Stop {
            reason: Reason::Unanswered,
            comments: unanswered,
        };
    }
    if last.round > 1
        && round_all_declined(review, automation, last.round)
        && round_all_declined(review, automation, last.round - 1)
    {
        return Step::stop(Reason::DeclinedTwice);
    }
    if last.round >= automation.max_rounds {
        return Step::stop(Reason::MaxRounds);
    }

    schedule_or_run(automation, last.round + 1, RunKind::Delegation, now, delay)
}

/// Map a non-completed run outcome to the automated review end reason.
fn failure_reason(ended: &Ended) -> Option<Reason> {
    match ended.outcome {
        Outcome::Completed => None,
        Outcome::Interrupted => Some(Reason::Interrupted),
        Outcome::Stopped | Outcome::Failed => Some(Reason::RunFailed),
    }
}

/// Return the run step for `(round, kind)` if it is due at `now` or `delay` is
/// non-positive; otherwise return [`Step::Wait`].
fn schedule_or_run(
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

/// Return the comment numbers that received an assistant `escalate` reply in
/// `pass`.
fn escalated_comments(review: &Review, pass: u32) -> Vec<u32> {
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

/// Return the open comment numbers sent in `pass` that have no assistant reply
/// from `pass`.
fn unanswered_comments(review: &Review, pass: &Pass) -> Vec<u32> {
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

/// Return `true` when passes in `round` recorded at least one assistant verdict
/// and every verdict was `decline`.
fn round_all_declined(review: &Review, automation: &Automation, round: u32) -> bool {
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
