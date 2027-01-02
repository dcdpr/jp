//! Core review data model and state transitions (`review.json`).
//!
//! [`Review`] holds the serialized state of a review: tracked file paths and
//! their renames ([`crate::renames`]) or comparison configuration, file
//! versions, comments, replies, passes, delegated reviews, automated reviews
//! ([`crate::automation`]), and reviewer progress ([`crate::progress`]).
//! Version file lookups and rename tracking for comparison reviews live in
//! [`crate::versions`].
//! All mutations validate invariants and return a [`Refusal`] on invalid state
//! transitions; disk I/O is handled by [`crate::store`] and
//! [`crate::snapshot`].

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
// `review.json` stores these as the HTTP API writes them.
pub use jp_review_api::{
    ComparisonRef, Draft, FileContent, FileEntry, Resolution, Role, State, Status, Verdict,
};
use serde::{Deserialize, Serialize};

use crate::{
    anchor::{Anchor, Target},
    automation::{AutomationRefusal, Automations},
    delegation::{Delegations, Proposal, Proposed},
    id::{CommentRef, ReviewId},
    moves::Move,
    pass::Passes,
    progress::Progress,
    renames::{Rename, RenameRefusal},
    suggestion::{Suggestion, SuggestionRefusal},
};

/// Current `review.json` schema version.
///
/// Kept at `1` while `jp-review` is in beta; older builds are not expected to
/// read files written by newer builds (see the crate docs).
pub const FORMAT: u32 = 1;

/// Label for a base version, produced by a `base` command or the base side of a
/// comparison.
pub const BASE_LABEL: &str = "base";

/// Map from workspace-relative file path to its recorded [`FileEntry`].
pub type Files = BTreeMap<String, FileEntry>;

/// Serialized state of a review in `review.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub format: u32,

    /// Monotonically increasing counter incremented on each write.
    pub revision: u64,

    pub title: String,
    pub author: String,
    pub created_at: DateTime<Utc>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<DateTime<Utc>>,

    /// Workspace-relative file paths for a named-file review, in the order
    /// provided; empty for a comparison review.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,

    /// Recorded renames of tracked files in chronological order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub renames: Vec<Rename>,

    /// Configured comparison for a comparison review, or `None` for a review of
    /// named files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison: Option<ComparisonRef>,

    pub versions: Vec<Version>,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<Comment>,

    /// Highest comment number allocated in this review, including withdrawn
    /// draft comments.
    #[serde(default)]
    pub last_comment: u32,

    #[serde(flatten)]
    pub passes: Passes,

    #[serde(flatten)]
    pub delegations: Delegations,

    #[serde(flatten)]
    pub automations: Automations,

    #[serde(flatten)]
    pub progress: Progress,
}

/// Snapshot of review files at a point in time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub number: u32,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,

    pub created_at: DateTime<Utc>,

    /// Base version number that a comparison working-tree version compares
    /// against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<u32>,

    pub files: Files,
}

/// Comment anchored to the review, a file, or a range, along with its reply
/// thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub number: u32,
    pub role: Role,
    pub author: String,
    pub created_at: DateTime<Utc>,

    #[serde(flatten)]
    pub content: Content,

    /// Pass number in which this comment was first sent to the assistant (or
    /// opened by the assistant); `None` while the comment is a reviewer draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<u32>,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<Reply>,

    /// Moves recorded for this comment after it was sent, in chronological
    /// order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moves: Vec<Move>,

    /// Pending reviewer reply to be sent in the next pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_reply: Option<Reply>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<DateTime<Utc>>,

    /// For a comment a delegated review proposed, where it came from and how
    /// the reviewer answered it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<Proposal>,

    /// For a delegated review's proposal that replies in a thread, the comment
    /// it replies to; a pass sends it there as a reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<u32>,
}

/// What a comment says, and what it is about.
///
/// An edit to a draft replaces it whole, once the result passes
/// [`Content::check`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Content {
    pub anchor: Anchor,

    /// Markdown; empty on a suggestion that needs no explanation.
    pub body: String,

    /// Text to replace the anchored range with, which makes the comment a
    /// suggestion; empty to suggest deleting the range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,

    /// Whether this comment is a question for the assistant to answer without
    /// editing files.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub question: bool,
}

/// A reply to a comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub role: Role,
    pub author: String,
    pub created_at: DateTime<Utc>,
    pub body: String,

    /// What the assistant made of a reviewer's comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,

    /// The pass that sent the reviewer's reply, or the one the assistant wrote
    /// its reply during.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<u32>,

    /// Anchor in the version recorded when the assistant replied, pointing to
    /// the change made for this comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<Anchor>,

    /// Anchor in the version recorded when the assistant replied, pointing to a
    /// passage the reply refers to without changing it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<Anchor>,

    /// For a reply a delegated review proposed, the proposal it was and how the
    /// reviewer answered it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed: Option<Proposed>,

    /// Replacement text suggested by the assistant with verdict `suggest`,
    /// awaiting the reviewer's decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<Suggestion>,
}

/// A comment to add to a review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewComment {
    pub role: Role,
    pub author: String,
    pub created_at: DateTime<Utc>,
    pub content: Content,
}

/// What an edit changes; `None` leaves that part as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edit {
    pub anchor: Option<Anchor>,
    pub suggestion: Option<String>,
    pub body: Option<String>,
    pub question: Option<bool>,

    /// Expected draft target (`Comment` or `Reply`).
    /// When `None`, edits whichever draft the comment currently holds.
    pub expects: Option<Draft>,
}

impl Edit {
    /// Return whether the edit specifies no fields to update.
    fn is_empty(&self) -> bool {
        self.body.is_none() && !self.changes_more_than_body()
    }

    /// Return whether the edit modifies fields that only a draft comment has
    /// (`anchor`, `suggestion`, or `question`).
    fn changes_more_than_body(&self) -> bool {
        self.anchor.is_some() || self.suggestion.is_some() || self.question.is_some()
    }
}

/// What a reply did to the comment's draft reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replied {
    Added,
    Replaced,
}

/// Why a review refused a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The review is closed.
    Closed,

    /// The comment with this number stands in the way, for the reason given.
    Comment(u32, Why),

    /// A comment or reply needs a body, unless the comment is a suggestion.
    EmptyBody,

    /// A suggestion replaces a range, and the comment is on none.
    SuggestionWithoutRange,

    /// A question cannot include a suggestion.
    QuestionWithSuggestion,

    /// An edit that changes nothing.
    NothingToChange,

    /// A pass with no comment waiting on the assistant, and no message.
    NothingToSend,

    /// The review runs its passes in this conversation, not the one named.
    Bound(String),

    /// The conversation named runs the review's delegated reviews, so its
    /// passes can't run there.
    Delegate(String),

    /// The pass with this number has not ended.
    PassRunning(u32),

    /// The delegated review with this number has not ended.
    DelegationRunning(u32),

    /// The delegated review with this number isn't the one running, so it
    /// proposes nothing.
    NotDelegating(u32),

    /// Refusal caused by automated review state or escalation rules.
    Automation(AutomationRefusal),

    /// Number of pending proposals awaiting the reviewer's answer.
    Proposals(usize),

    /// An approval is of a range of a file, and the anchor names none.
    ApprovalWithoutRange,

    /// No approval carries this number.
    Approval(u32),

    /// Only range-anchored comments can be moved, and only to another range.
    MoveWithoutRange,

    /// The assistant's suggestion on this comment cannot be applied or
    /// rejected.
    Suggestion(u32, SuggestionRefusal),

    /// A tracked file cannot be renamed as requested.
    Rename(RenameRefusal),
}

/// What about a comment stands in the way of a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// No comment carries the number.
    Missing,

    /// The comment was withdrawn while a draft.
    Withdrawn,

    /// The comment is a draft, so it has nothing to reply to or resolve.
    Draft,

    /// The comment was sent, so it is no longer a draft to change or withdraw.
    Sent,

    /// The comment is resolved, so it takes no reply.
    Resolved,

    /// The comment holds a draft reply, which resolving it would strand.
    DraftReply,

    /// A draft reply has only a body to change.
    ReplyAnchor,

    /// The assistant spoke last in the comment, so a pass has nothing of it to
    /// send.
    Answered,

    /// A reply to the reviewer's comment needs a verdict.
    VerdictRequired,

    /// A reply to the assistant's own comment takes no verdict.
    VerdictRefused,

    /// The comment is a pending proposal and must be answered first.
    Proposed,

    /// The comment is not a pending proposal.
    NotProposed,

    /// The comment is a delegated review's, whose text the reviewer doesn't
    /// change.
    Delegated,

    /// The comment was a proposed reply, which a pass sent as a reply in the
    /// thread of the comment with this number.
    SentInto(u32),

    /// Suggestions cannot be moved because their replacement text applies to
    /// the original range.
    Suggestion,
}

impl Refusal {
    /// The refusal as it reads to the user, naming comments in the review `id`.
    pub fn message(&self, id: ReviewId) -> String {
        match self {
            Self::Closed => format!("{id} is closed."),
            Self::Comment(number, why) => why.message(CommentRef {
                review: id,
                number: *number,
            }),
            Self::EmptyBody => "The body is empty.".to_owned(),
            Self::SuggestionWithoutRange => {
                "A suggestion replaces a range of a file, and the comment is on none.".to_owned()
            }
            Self::QuestionWithSuggestion => "A question cannot include a suggestion.".to_owned(),
            Self::NothingToChange => "The edit changes nothing.".to_owned(),
            Self::NothingToSend => format!(
                "{id} has nothing to send: no draft, and no comment waiting on the assistant. \
                 Pass `-m` to send a message on its own."
            ),
            Self::Bound(conversation) => format!(
                "{id} runs its passes in {conversation}; leave out `--id` to continue there."
            ),
            Self::Delegate(conversation) => format!(
                "{conversation} runs {id}'s delegated reviews; specify another conversation, or \
                 omit `--id`."
            ),
            Self::PassRunning(number) => format!("Pass {number} of {id} has not ended."),
            Self::DelegationRunning(number) => {
                format!("Delegated review {number} of {id} has not ended.")
            }
            Self::NotDelegating(number) => {
                format!("Delegated review {number} of {id} is not running.")
            }
            Self::Automation(why) => why.message(id),
            Self::Proposals(count) => pending_proposals_message(id, *count),
            Self::ApprovalWithoutRange => {
                "An approval is of a range of a file: lines, or a span within them.".to_owned()
            }
            Self::Approval(number) => format!("{id} has no approval {number}."),
            Self::MoveWithoutRange => {
                "Only range-anchored comments can be moved, and only to another range.".to_owned()
            }
            Self::Suggestion(number, why) => why.message(CommentRef {
                review: id,
                number: *number,
            }),
            Self::Rename(why) => why.message(id),
        }
    }
}

/// Format the refusal message for `count` pending proposals in review `id`.
fn pending_proposals_message(id: ReviewId, count: usize) -> String {
    let them = if count == 1 {
        "1 proposal waits".to_owned()
    } else {
        format!("{count} proposals wait")
    };

    format!(
        "{them} in {id}; endorse, refer, or dismiss them before sending a pass (`jp review \
         endorse --all {id}`, `jp review refer --all {id}`, or `jp review dismiss --all {id}`)."
    )
}

/// Reason a review mutation failed: a model refusal, invalid input, or an I/O
/// or internal error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Refused(ReviewId, Refusal),

    /// Request input is invalid against the workspace (for example, a path
    /// outside the workspace, a missing file, or a non-UTF-8 file).
    Invalid(String),

    Other(String),
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<Failure> for String {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Refused(id, refusal) => refusal.message(id),
            Failure::Invalid(message) | Failure::Other(message) => message,
        }
    }
}

impl Why {
    /// The refusal as it reads to the user, naming `comment`.
    // qual:allow(complexity, max_cyclomatic=15) reason: "a flat match from each
    // variant to its message"
    fn message(self, comment: CommentRef) -> String {
        match self {
            Self::Missing => format!("No comment {comment}."),
            Self::Withdrawn => format!("{comment} was withdrawn."),
            Self::Draft => format!("{comment} is a draft, not yet sent."),
            Self::Sent => format!("{comment} has been sent, so it is no longer a draft to change."),
            Self::Resolved => format!("{comment} is resolved."),
            Self::DraftReply => {
                format!("{comment} holds a draft reply; withdraw it before resolving the comment.")
            }
            Self::ReplyAnchor => {
                format!("{comment} holds a draft reply, which has only a body to change.")
            }
            Self::Answered => {
                format!("The assistant answered {comment} last; reply to it before sending it.")
            }
            Self::VerdictRequired => format!(
                "A reply to {comment}, the reviewer's comment, needs a verdict: accept, amend, \
                 decline, defer, ask, answered, or suggest."
            ),
            Self::VerdictRefused => {
                format!("{comment} was opened by the assistant, so a reply to it takes no verdict.")
            }
            Self::Proposed => {
                format!("{comment} is a proposal; endorse, refer, or dismiss it first.")
            }
            Self::NotProposed => format!("{comment} is not a pending proposal."),
            Self::Delegated => format!(
                "{comment} is a delegated review's, and its text stays as written; reply to it, \
                 or write a comment of your own."
            ),
            Self::SentInto(thread) => format!("{comment} was sent as a reply in {}.", CommentRef {
                review: comment.review,
                number: thread,
            }),
            Self::Suggestion => format!(
                "{comment} is a suggestion and cannot be moved; reply with a new suggestion, or \
                 resolve it and open a new comment."
            ),
        }
    }
}

impl Review {
    /// A review of `paths`, with no versions or comments yet.
    pub fn new(
        title: String,
        author: String,
        created_at: DateTime<Utc>,
        paths: Vec<String>,
    ) -> Self {
        Self {
            format: FORMAT,
            revision: 1,
            title,
            author,
            created_at,
            closed_at: None,
            paths,
            renames: vec![],
            comparison: None,
            versions: vec![],
            comments: vec![],
            last_comment: 0,
            passes: Passes::default(),
            delegations: Delegations::default(),
            automations: Automations::default(),
            progress: Progress::default(),
        }
    }

    pub fn state(&self) -> State {
        match self.closed_at {
            Some(_) => State::Closed,
            None => State::Open,
        }
    }

    pub fn latest(&self) -> Option<&Version> {
        self.versions.last()
    }

    pub fn version(&self, number: u32) -> Option<&Version> {
        self.versions
            .iter()
            .find(|version| version.number == number)
    }

    /// Return the base version that the latest version compares against, or the
    /// first version labelled [`BASE_LABEL`] in a named-file review.
    pub fn base(&self) -> Option<u32> {
        let labelled = || {
            self.versions
                .iter()
                .find(|version| version.label.as_deref() == Some(BASE_LABEL))
                .map(|version| version.number)
        };

        self.latest()
            .and_then(|latest| latest.base)
            .or_else(labelled)
    }

    /// Record `files` as the next version, returning its number.
    pub fn record(&mut self, files: Files, label: Option<&str>, at: DateTime<Utc>) -> u32 {
        let number = self.latest().map_or(1, |latest| latest.number + 1);
        self.versions.push(Version {
            number,
            label: label.map(ToOwned::to_owned),
            created_at: at,
            base: None,
            files,
        });

        number
    }

    /// Refuse any change once the review is closed.
    pub fn writable(&self) -> Result<(), Refusal> {
        match self.state() {
            State::Open => Ok(()),
            State::Closed => Err(Refusal::Closed),
        }
    }

    pub fn comment(&self, number: u32) -> Result<&Comment, Refusal> {
        let missing = missing(&self.comments, self.last_comment, number);
        self.comments
            .iter()
            .find(|comment| comment.number == number)
            .ok_or(missing)
    }

    pub(crate) fn comment_mut(&mut self, number: u32) -> Result<&mut Comment, Refusal> {
        let missing = missing(&self.comments, self.last_comment, number);
        self.comments
            .iter_mut()
            .find(|comment| comment.number == number)
            .ok_or(missing)
    }

    /// Add a comment, returning the number it takes.
    ///
    /// A reviewer's comment starts as a draft; an assistant's is open, and
    /// belongs to the pass running when it was opened.
    pub fn add_comment(&mut self, new: NewComment) -> Result<u32, Refusal> {
        self.writable()?;
        new.content.check()?;

        let pass = match new.role {
            Role::Reviewer => None,
            Role::Assistant => self.passes.running().map(|pass| pass.number),
        };
        let highest = self.comments.iter().map(|comment| comment.number).max();
        let number = self.last_comment.max(highest.unwrap_or(0)) + 1;
        self.last_comment = number;
        self.comments.push(Comment {
            number,
            role: new.role,
            author: new.author,
            created_at: new.created_at,
            content: new.content,
            pass,
            replies: vec![],
            moves: vec![],
            draft_reply: None,
            resolved_at: None,
            proposal: None,
            reply_to: None,
        });

        Ok(number)
    }

    /// Write the reviewer's draft reply on an open comment, replacing any it
    /// holds.
    pub fn reply(
        &mut self,
        number: u32,
        author: String,
        at: DateTime<Utc>,
        body: String,
    ) -> Result<Replied, Refusal> {
        self.writable()?;
        if body.trim().is_empty() {
            return Err(Refusal::EmptyBody);
        }

        let comment = self.comment_mut(number)?;
        comment.open()?;

        let replaced = comment.draft_reply.replace(Reply {
            role: Role::Reviewer,
            author,
            created_at: at,
            body,
            verdict: None,
            pass: None,
            change: None,
            reference: None,
            proposed: None,
            suggestion: None,
        });

        Ok(match replaced {
            Some(_) => Replied::Replaced,
            None => Replied::Added,
        })
    }

    /// Record the assistant's reply to a sent comment, as part of the pass
    /// running, if one is.
    ///
    /// A reply to a reviewer comment requires a verdict; a reply to an
    /// assistant comment omits `verdict` unless escalating (`escalate`).
    /// The verdict `escalate` is refused outside an automated review pass with
    /// escalation enabled ([`Review::may_escalate`]).
    pub fn answer(&mut self, number: u32, mut reply: Reply) -> Result<(), Refusal> {
        self.writable()?;
        if reply.body.trim().is_empty() {
            return Err(Refusal::EmptyBody);
        }
        if reply.verdict == Some(Verdict::Escalate) && !self.may_escalate() {
            return Err(Refusal::Automation(AutomationRefusal::Escalation(number)));
        }
        reply.pass = self.passes.running().map(|pass| pass.number);

        let comment = self.comment_mut(number)?;
        comment.open()?;
        match (comment.role, reply.verdict) {
            (Role::Reviewer, None) => return Err(Refusal::Comment(number, Why::VerdictRequired)),
            // `escalate` ends the automated review instead of judging the
            // comment, so a reply in the assistant's own thread may carry it.
            (Role::Assistant, Some(verdict)) if verdict != Verdict::Escalate => {
                return Err(Refusal::Comment(number, Why::VerdictRefused));
            }
            _ => {}
        }
        comment.replies.push(reply);

        Ok(())
    }

    /// Change a draft comment, or the body of the draft reply on a sent one.
    ///
    /// A delegated review's comment keeps its text as the delegate wrote it.
    /// Refused when the comment no longer holds the draft `edit` expects.
    pub fn edit(&mut self, number: u32, edit: Edit) -> Result<Draft, Refusal> {
        self.writable()?;
        if edit.is_empty() {
            return Err(Refusal::NothingToChange);
        }

        let comment = self.comment_mut(number)?;
        if comment.unsent_proposal() {
            return Err(Refusal::Comment(number, Why::Delegated));
        }
        let draft = comment.status() == Status::Draft;
        expected(number, draft, edit.expects)?;
        if draft {
            let content = comment.content.edited(edit);
            content.check()?;
            comment.content = content;
            return Ok(Draft::Comment);
        }

        let reply = comment
            .draft_reply
            .as_mut()
            .ok_or(Refusal::Comment(number, Why::Sent))?;
        if edit.changes_more_than_body() {
            return Err(Refusal::Comment(number, Why::ReplyAnchor));
        }
        let body = edit.body.unwrap_or_default();
        if body.trim().is_empty() {
            return Err(Refusal::EmptyBody);
        }
        reply.body = body;

        Ok(Draft::Reply)
    }

    /// Withdraw a draft comment (retiring its number) or the draft reply on a
    /// submitted comment.
    ///
    /// A delegated review's comment isn't the reviewer's to withdraw: it is
    /// dismissed instead, and stays.
    /// Returns an error if `expects` is `Some` and does not match the draft
    /// kind the comment currently holds.
    pub fn withdraw(&mut self, number: u32, expects: Option<Draft>) -> Result<Draft, Refusal> {
        self.writable()?;
        let missing = missing(&self.comments, self.last_comment, number);
        let index = self
            .comments
            .iter()
            .position(|comment| comment.number == number)
            .ok_or(missing)?;

        let comment = &self.comments[index];
        if comment.unsent_proposal() {
            return Err(Refusal::Comment(number, Why::Delegated));
        }
        let draft = comment.status() == Status::Draft;
        expected(number, draft, expects)?;
        if draft {
            self.comments.remove(index);
            return Ok(Draft::Comment);
        }

        self.comments[index]
            .draft_reply
            .take()
            .map(|_| Draft::Reply)
            .ok_or(Refusal::Comment(number, Why::Sent))
    }

    /// Mark an open comment resolved.
    pub fn resolve(&mut self, number: u32, at: DateTime<Utc>) -> Result<Resolution, Refusal> {
        self.writable()?;
        let comment = self.comment_mut(number)?;

        match comment.status() {
            Status::Proposed => Err(Refusal::Comment(number, Why::Proposed)),
            Status::Draft => Err(Refusal::Comment(number, Why::Draft)),
            Status::Resolved | Status::Dismissed => Ok(Resolution::AlreadyResolved),
            Status::Open if comment.draft_reply.is_some() => {
                Err(Refusal::Comment(number, Why::DraftReply))
            }
            Status::Open => {
                comment.resolved_at = Some(at);
                Ok(Resolution::Resolved)
            }
        }
    }

    /// The open comments whose last reply is the assistant accepting them, with
    /// no draft reply waiting.
    pub fn accepted(&self) -> Vec<u32> {
        self.comments
            .iter()
            .filter(|comment| comment.status() == Status::Open && comment.draft_reply.is_none())
            .filter(|comment| {
                comment.replies.last().is_some_and(|reply| {
                    reply.role == Role::Assistant && reply.verdict == Some(Verdict::Accept)
                })
            })
            .map(|comment| comment.number)
            .collect()
    }

    /// Close the review, returning `false` when it was closed already.
    ///
    /// Refused while a pass, delegated review, or automated review is running.
    pub fn close(&mut self, at: DateTime<Utc>) -> Result<bool, Refusal> {
        if self.closed_at.is_some() {
            return Ok(false);
        }
        self.idle()?;
        self.unautomated()?;

        self.closed_at = Some(at);
        Ok(true)
    }

    /// Open a closed review again, returning `false` when it was open already.
    pub fn reopen(&mut self) -> bool {
        self.closed_at.take().is_some()
    }
}

/// Verify that comment `number`'s current draft state (`is_draft_comment`)
/// matches `expects`, if specified.
///
/// Prevents an edit or withdrawal intended for a draft comment from mutating a
/// draft reply after the comment has been submitted (or vice versa).
fn expected(number: u32, draft: bool, expects: Option<Draft>) -> Result<(), Refusal> {
    match (expects, draft) {
        (Some(Draft::Comment), false) => Err(Refusal::Comment(number, Why::Sent)),
        (Some(Draft::Reply), true) => Err(Refusal::Comment(number, Why::Draft)),
        _ => Ok(()),
    }
}

/// Why none of `comments` carries `number` in a review whose highest comment
/// number allocated is `last`: a proposed reply a pass sent into a thread lives
/// there, and a number taken before was withdrawn.
fn missing(comments: &[Comment], last: u32, number: u32) -> Refusal {
    let sent_into = comments.iter().find(|comment| {
        comment.replies.iter().any(|reply| {
            reply
                .proposed
                .as_ref()
                .is_some_and(|found| found.number == number)
        })
    });
    if let Some(thread) = sent_into {
        return Refusal::Comment(number, Why::SentInto(thread.number));
    }

    let why = if (1..=last).contains(&number) {
        Why::Withdrawn
    } else {
        Why::Missing
    };

    Refusal::Comment(number, why)
}

impl Comment {
    /// Return the comment's current lifecycle status.
    ///
    /// A delegated proposal starts as `Proposed`.
    /// Once endorsed, referred, or dismissed with `share`, it becomes `Draft`
    /// until a pass sends it.
    /// A dismissal without `share` stays `Dismissed`.
    pub fn status(&self) -> Status {
        let unsent = self.role == Role::Reviewer && self.pass.is_none();
        let proposal = self.proposal.as_ref().filter(|_| unsent);

        if self.resolved_at.is_some() {
            Status::Resolved
        } else if proposal.is_some_and(|found| found.dismissed_at.is_some() && !found.shared) {
            Status::Dismissed
        } else if proposal.is_some_and(|found| {
            found.endorsed_at.is_none()
                && found.referred_at.is_none()
                && found.dismissed_at.is_none()
        }) {
            Status::Proposed
        } else if unsent {
            Status::Draft
        } else {
            Status::Open
        }
    }

    /// Whether the comment is a delegated review's that no pass has sent:
    /// waiting, answered, or dismissed, its text stays as the delegate wrote
    /// it.
    fn unsent_proposal(&self) -> bool {
        self.proposal.is_some()
            && matches!(
                self.status(),
                Status::Proposed | Status::Draft | Status::Dismissed
            )
    }

    /// Refuse a reply to a comment that isn't open.
    pub(crate) fn open(&self) -> Result<(), Refusal> {
        match self.status() {
            Status::Open => Ok(()),
            Status::Proposed => Err(Refusal::Comment(self.number, Why::Proposed)),
            Status::Draft => Err(Refusal::Comment(self.number, Why::Draft)),
            Status::Resolved | Status::Dismissed => {
                Err(Refusal::Comment(self.number, Why::Resolved))
            }
        }
    }

    /// Reopen a resolved or dismissed comment, returning `false` if it is
    /// already open.
    ///
    /// Reopening a dismissed proposal returns it to pending status, and
    /// reopening a comment whose latest suggestion was rejected restores that
    /// suggestion to pending status.
    /// Draft comments cannot be reopened.
    pub fn reopen(&mut self) -> Result<bool, Refusal> {
        match self.status() {
            Status::Proposed => Err(Refusal::Comment(self.number, Why::Proposed)),
            Status::Draft => Err(Refusal::Comment(self.number, Why::Draft)),
            Status::Open => Ok(false),
            Status::Resolved => {
                self.resolved_at = None;
                self.clear_suggestion_rejection();
                Ok(true)
            }
            Status::Dismissed => {
                if let Some(proposal) = &mut self.proposal {
                    proposal.dismissed_at = None;
                    proposal.shared = false;
                }
                Ok(true)
            }
        }
    }

    /// Whether the comment holds something the assistant hasn't answered: it is
    /// a draft, holds a draft reply, or the reviewer wrote in it last.
    pub fn awaits_assistant(&self) -> bool {
        let last = self.replies.last().map_or(self.role, |reply| reply.role);

        match self.status() {
            Status::Resolved | Status::Proposed | Status::Dismissed => false,
            Status::Draft => true,
            Status::Open => self.draft_reply.is_some() || last == Role::Reviewer,
        }
    }

    /// What the reviewer wrote in the comment since the assistant last did:
    /// whether that includes the comment's own body, and the replies.
    pub fn unanswered(&self) -> (bool, &[Reply]) {
        let answered = self
            .replies
            .iter()
            .rposition(|reply| reply.role == Role::Assistant);

        match answered {
            Some(index) => (false, &self.replies[index + 1..]),
            None => (self.role == Role::Reviewer, &self.replies),
        }
    }
}

impl Content {
    /// Validate that the comment has a body or suggestion, that any suggestion
    /// targets a range, and that a question does not include a suggestion.
    pub fn check(&self) -> Result<(), Refusal> {
        let range = matches!(self.anchor.target, Target::Range(..));
        match &self.suggestion {
            Some(_) if !range => Err(Refusal::SuggestionWithoutRange),
            Some(_) if self.question => Err(Refusal::QuestionWithSuggestion),
            None if self.body.trim().is_empty() => Err(Refusal::EmptyBody),
            _ => Ok(()),
        }
    }

    /// This content, with what `edit` names changed.
    fn edited(&self, edit: Edit) -> Self {
        Self {
            anchor: edit.anchor.unwrap_or_else(|| self.anchor.clone()),
            body: edit.body.unwrap_or_else(|| self.body.clone()),
            suggestion: edit.suggestion.or_else(|| self.suggestion.clone()),
            question: edit.question.unwrap_or(self.question),
        }
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
