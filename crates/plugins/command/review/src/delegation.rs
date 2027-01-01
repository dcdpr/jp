//! Delegated reviews: turns in which a model reviews a review's files on the
//! reviewer's behalf and proposes comments, which the reviewer endorses,
//! refers, or dismisses.
//!
//! [`Delegations`] is flattened into [`Review`] in `review.json`:
//!
//! ```json
//! "delegations": [
//!   {
//!     "number": 1,
//!     "profile": "rfd",
//!     "author": "Jane Doe <jane@example.com>",
//!     "created_at": "2026-12-08T10:00:00Z",
//!     "version": 3,
//!     "conversation": "jp-c17650000000",
//!     "ended": { "outcome": "completed", "at": "2026-12-08T10:03:00Z", "version": 3 }
//!   }
//! ],
//! "delegates": { "rfd": "jp-c17650000000" }
//! ```
//!
//! A delegated review is not a pass: it sends nothing to the assistant, binds
//! no conversation to the review, and records no verdicts.
//! Proposed comments belong to the delegate (authored under its profile's
//! label) until the reviewer answers them: endorsing sends the proposal on the
//! next pass, referring sends it for the assistant to evaluate, or to act on
//! when the referral allows edits, and dismissing omits it from passes unless
//! the reviewer shares it.
//! An automated review ([`crate::automation`]) refers the proposals of its
//! delegated reviews itself, with edits allowed.
//! It takes the review's `.pass` lock all the same, so a pass and a delegated
//! review never run at once.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use jp_review_api::RunKind;
use serde::{Deserialize, Serialize};

use crate::{
    automation::RoundRef,
    model::{Comment, NewComment, Refusal, Reply, Review, Role, Status, Why},
    pass::{Ended, Outcome},
};

/// A review's delegated reviews, and the conversation each profile's run in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delegations {
    /// Every delegated review, in the order they were started.
    #[serde(default, rename = "delegations", skip_serializing_if = "Vec::is_empty")]
    pub list: Vec<Delegation>,

    /// The conversation each profile's delegated reviews run in, by profile.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub delegates: BTreeMap<String, String>,
}

/// One delegated review, and how its turn ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delegation {
    pub number: u32,

    /// The profile it runs under.
    pub profile: String,

    /// Reviewer who started the delegated review.
    pub author: String,
    pub created_at: DateTime<Utc>,

    /// The version it reviews; its proposals are anchored there.
    pub version: u32,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,

    /// The conversation its turn runs in; `None` until the host creates the
    /// profile's first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,

    /// How it ended; `None` while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<Ended>,
}

/// Where a proposed comment came from, and how the reviewer answered it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    /// The delegated review that proposed it.
    pub delegation: u32,

    /// When the reviewer endorsed it, which sends it with the next pass.
    #[serde(default, alias = "kept_at", skip_serializing_if = "Option::is_none")]
    pub endorsed_at: Option<DateTime<Utc>>,

    /// Timestamp when the reviewer referred the proposal to the assistant for
    /// evaluation without endorsing it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referred_at: Option<DateTime<Utc>>,

    /// When the reviewer dismissed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismissed_at: Option<DateTime<Utc>>,

    /// Whether a dismissed proposal goes to the assistant all the same, for its
    /// view on the dismissal.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,

    /// Whether a referred proposal lets the assistant edit files for it when it
    /// agrees, instead of only evaluating it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edit: bool,

    /// The automated review that referred the proposal, unread by the reviewer;
    /// `None` when the reviewer answered it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation: Option<u32>,

    /// Where the note on the reviewer's latest answer starts in the comment's
    /// replies: the replies before it are notes on answers reopening set aside.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub notes_from: usize,
}

/// Predicate for skipping zero counts during serialization.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes a reference"
)]
fn is_zero(count: &usize) -> bool {
    *count == 0
}

impl Comment {
    /// Whether the reply at `index` is a note the reviewer wrote on an earlier
    /// answer to this proposal, which reopening it set aside.
    ///
    /// It stays in the thread for the delegate to read, and no pass sends it: a
    /// note goes with the answer it was written on.
    pub(crate) fn set_aside(&self, index: usize) -> bool {
        let Some(proposal) = &self.proposal else {
            return false;
        };

        index < proposal.notes_from
            && self
                .replies
                .get(index)
                .is_some_and(|reply| reply.role == Role::Reviewer && reply.pass.is_none())
    }
}

/// A reply in a thread that a delegated review proposed, once a pass sent it:
/// the number it had as a proposal, and how the reviewer answered it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposed {
    pub number: u32,

    #[serde(flatten)]
    pub proposal: Proposal,
}

/// How the reviewer answers a proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// The reviewer stands behind it: the next pass sends it.
    Endorse,

    /// The reviewer has not judged the finding.
    /// The next pass sends it for the assistant to evaluate and propose a
    /// change without editing any files; with `edit`, the assistant edits the
    /// files for it when it agrees.
    Refer { edit: bool },

    /// The reviewer disagrees; `share` sends it with the next pass all the
    /// same, for the assistant's view on the dismissal.
    Dismiss { share: bool },
}

/// A delegated review to record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDelegation {
    pub profile: String,
    pub author: String,
    pub created_at: DateTime<Utc>,
    pub version: u32,
    pub message: Option<String>,

    /// The round of an automated review that starts it; `None` when the
    /// reviewer does.
    pub round: Option<RoundRef>,
}

impl Delegations {
    /// The delegated review that hasn't ended, if one hasn't.
    pub fn running(&self) -> Option<&Delegation> {
        self.list
            .iter()
            .find(|delegation| delegation.ended.is_none())
    }

    pub fn get(&self, number: u32) -> Option<&Delegation> {
        self.list
            .iter()
            .find(|delegation| delegation.number == number)
    }

    /// Record every delegated review without an outcome as interrupted,
    /// returning their numbers.
    pub fn interrupt(&mut self, at: DateTime<Utc>) -> Vec<u32> {
        let mut interrupted = vec![];
        for delegation in self.list.iter_mut().filter(|found| found.ended.is_none()) {
            delegation.ended = Some(Ended {
                outcome: Outcome::Interrupted,
                at,
                version: None,
                error: None,
                answer: None,
            });
            interrupted.push(delegation.number);
        }

        interrupted
    }

    /// Record that delegated review `number` runs in `conversation`, which the
    /// host created for it, and its profile's later runs with it.
    pub fn created(&mut self, number: u32, conversation: &str) {
        let Some(delegation) = self.list.iter_mut().find(|found| found.number == number) else {
            return;
        };
        delegation.conversation = Some(conversation.to_owned());
        self.delegates
            .insert(delegation.profile.clone(), conversation.to_owned());
    }

    /// Record how delegated review `number` ended.
    pub fn end(&mut self, number: u32, ended: Ended) {
        if let Some(delegation) = self.list.iter_mut().find(|found| found.number == number) {
            delegation.ended = Some(ended);
        }
    }

    /// The latest delegated review before `number` whose turn ran in the same
    /// conversation, which a later run's message reports on.
    pub fn previous(&self, number: u32) -> Option<&Delegation> {
        let conversation = self.get(number)?.conversation.as_deref()?;

        self.list
            .iter()
            .rev()
            .filter(|found| found.number < number)
            .filter(|found| found.conversation.as_deref() == Some(conversation))
            .find(|found| found.ended.as_ref().is_some_and(Ended::ran))
    }

    /// The delegated review running in `conversation`, which may propose.
    pub fn proposing(&self, conversation: &str) -> Option<&Delegation> {
        self.running()
            .filter(|_| !conversation.is_empty())
            .filter(|found| found.conversation.as_deref() == Some(conversation))
    }

    /// Whether `conversation` is one a profile's delegated reviews run in.
    pub fn delegates_in(&self, conversation: &str) -> bool {
        !conversation.is_empty()
            && (self.delegates.values().any(|found| found == conversation)
                || self.proposing(conversation).is_some())
    }
}

impl Review {
    /// Record a delegated review, returning its number.
    ///
    /// It runs in the conversation its profile's earlier runs did, or a new
    /// one, and only while no pass or other delegated review runs.
    /// One the reviewer starts while an automated review waits ends that
    /// automated review as superseded.
    pub fn delegate(&mut self, new: NewDelegation) -> Result<u32, Refusal> {
        self.writable()?;
        self.idle()?;
        self.admits_run(new.round)?;

        let number = self
            .delegations
            .list
            .last()
            .map_or(1, |delegation| delegation.number + 1);
        let conversation = self.delegations.delegates.get(&new.profile).cloned();
        self.delegations.list.push(Delegation {
            number,
            profile: new.profile,
            author: new.author,
            created_at: new.created_at,
            version: new.version,
            message: new.message,
            conversation,
            ended: None,
        });
        self.note_run(new.round, RunKind::Delegation, number, new.created_at);

        Ok(number)
    }

    /// Refuse a turn while one runs: a pass, or a delegated review.
    pub fn idle(&self) -> Result<(), Refusal> {
        if let Some(pass) = self.passes.running() {
            return Err(Refusal::PassRunning(pass.number));
        }
        if let Some(delegation) = self.delegations.running() {
            return Err(Refusal::DelegationRunning(delegation.number));
        }

        Ok(())
    }

    /// Add a comment the running delegated review `delegation` proposes,
    /// returning its number.
    ///
    /// It sits on the reviewer's side of the review, written as `new.author`,
    /// the delegate's profile, and waits for the reviewer to answer it.
    pub fn propose(&mut self, delegation: u32, new: NewComment) -> Result<u32, Refusal> {
        self.delegations
            .running()
            .filter(|found| found.number == delegation)
            .ok_or(Refusal::NotDelegating(delegation))?;

        let number = self.add_comment(NewComment {
            role: Role::Reviewer,
            ..new
        })?;
        if let Ok(comment) = self.comment_mut(number) {
            comment.proposal = Some(Proposal {
                delegation,
                notes_from: 0,
                endorsed_at: None,
                referred_at: None,
                dismissed_at: None,
                shared: false,
                edit: false,
                automation: None,
            });
        }

        Ok(number)
    }

    /// Add a reply the running delegated review `delegation` proposes in the
    /// thread of comment `target`, returning the proposal's number.
    ///
    /// It is answered as any proposal is, and a pass sends it as a reply in
    /// `target`'s thread; `target` has to be open, as a reply it gets is.
    pub fn propose_reply(
        &mut self,
        delegation: u32,
        target: u32,
        new: NewComment,
    ) -> Result<u32, Refusal> {
        self.delegations
            .running()
            .filter(|found| found.number == delegation)
            .ok_or(Refusal::NotDelegating(delegation))?;
        self.comment(target)?.open()?;

        let number = self.propose(delegation, new)?;
        self.comment_mut(number)?.reply_to = Some(target);

        Ok(number)
    }

    /// Answer proposal `number` as `answer` says, at `at`, with the reviewer's
    /// `note`, a reply in its thread, when one is given.
    ///
    /// Nothing is removed: a dismissed proposal stays in the review, closed.
    pub fn answer_proposal(
        &mut self,
        number: u32,
        answer: Answer,
        at: DateTime<Utc>,
        note: Option<Reply>,
    ) -> Result<(), Refusal> {
        self.writable()?;
        let comment = self.comment_mut(number)?;
        if comment.status() != Status::Proposed {
            return Err(Refusal::Comment(number, Why::NotProposed));
        }
        if let Some(note) = &note
            && note.body.trim().is_empty()
        {
            return Err(Refusal::EmptyBody);
        }
        let Some(proposal) = &mut comment.proposal else {
            return Err(Refusal::Comment(number, Why::NotProposed));
        };
        match answer {
            Answer::Endorse => proposal.endorsed_at = Some(at),
            Answer::Refer { edit } => {
                proposal.referred_at = Some(at);
                proposal.edit = edit;
            }
            Answer::Dismiss { share } => {
                proposal.dismissed_at = Some(at);
                proposal.shared = share;
            }
        }
        // A note on an answer before this one, which a reopening set aside,
        // isn't sent with it.
        proposal.notes_from = comment.replies.len();
        comment.replies.extend(note);

        Ok(())
    }

    /// The proposals waiting for the reviewer's answer, by number.
    pub fn proposals(&self) -> Vec<u32> {
        self.comments
            .iter()
            .filter(|comment| comment.status() == Status::Proposed)
            .map(|comment| comment.number)
            .collect()
    }

    /// The profile the delegated review that proposed `comment` ran under.
    pub fn proposed_by(&self, proposal: &Proposal) -> Option<&str> {
        self.delegations
            .get(proposal.delegation)
            .map(|found| found.profile.as_str())
    }
}

#[cfg(test)]
#[path = "delegation_tests.rs"]
mod tests;
