//! Suggestions an assistant's reply carries: replacement text for a range of a
//! file, which the reviewer applies or rejects.
//!
//! A reply with the verdict `suggest` holds a [`Suggestion`] in `review.json`:
//!
//! ```json
//! {
//!   "role": "assistant",
//!   "verdict": "suggest",
//!   "body": "The finding holds; this names the interface.",
//!   "suggestion": {
//!     "anchor": { "version": 3, "path": "docs/a.md", "range": "42:5-42:31" },
//!     "replacement": "loopback",
//!     "applied_at": "2026-12-08T10:05:00Z"
//!   }
//! }
//! ```
//!
//! The assistant edits no file for a suggestion.
//! The reviewer answers the latest suggestion in a comment's thread: applying
//! it writes the replacement to the file, and rejecting it changes nothing, and
//! either resolves the comment.
//! A reviewer who replies in the thread instead leaves the suggestion pending,
//! and a later reply of the assistant's that carries a suggestion replaces it.
//! An answered suggestion's comment is resolved, so no pass sends its thread:
//! the next pass reports the answer on its own, and records that it did in
//! `told`.
//!
//! This module holds the record and its transitions; [`crate::suggested`]
//! writes the file.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    anchor::Anchor,
    id::CommentRef,
    model::{Comment, Refusal, Reply, Review, Why},
};

/// Replacement text an assistant's reply suggests for a range, and how the
/// reviewer answered it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    /// The range the replacement is for, in the version recorded when the
    /// assistant replied.
    pub anchor: Anchor,

    /// Text to replace the range with; empty to delete it.
    pub replacement: String,

    /// When the reviewer applied it, which wrote the replacement to the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_at: Option<DateTime<Utc>>,

    /// When the reviewer rejected it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejected_at: Option<DateTime<Utc>>,

    /// Pass number that first reported the reviewer's answer to the assistant;
    /// `None` until a pass is sent after the answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<u32>,
}

/// Why a suggestion of the assistant's on a comment can't be applied or
/// rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unanswerable {
    /// No reply in the comment holds a suggestion the reviewer hasn't applied
    /// or rejected.
    Missing,

    /// The text the suggestion replaces changed since the assistant suggested
    /// the change.
    Outdated,
}

impl Unanswerable {
    /// The refusal as it reads to the user, naming `comment`.
    pub fn message(self, comment: CommentRef) -> String {
        match self {
            Self::Missing => {
                format!("{comment} holds no suggestion waiting to be applied or rejected.")
            }
            Self::Outdated => format!(
                "The text the suggestion on {comment} replaces changed since the assistant \
                 suggested it; reply in its thread to ask for another."
            ),
        }
    }
}

impl Suggestion {
    /// A suggestion to replace the range `anchor` names with `replacement`,
    /// which the reviewer hasn't answered.
    pub fn new(anchor: Anchor, replacement: String) -> Self {
        Self {
            anchor,
            replacement,
            applied_at: None,
            rejected_at: None,
            told: None,
        }
    }

    /// Whether the reviewer has neither applied nor rejected it.
    fn unanswered(&self) -> bool {
        self.applied_at.is_none() && self.rejected_at.is_none()
    }
}

impl Comment {
    /// The index of the reply holding the latest suggestion in the thread.
    fn suggesting(&self) -> Option<usize> {
        self.replies
            .iter()
            .rposition(|reply| reply.suggestion.is_some())
    }

    /// The suggestion the reviewer can apply or reject, with the index of the
    /// reply holding it: the latest in the thread, while it is unanswered.
    ///
    /// An earlier suggestion was replaced by the latest, whatever became of
    /// that one.
    pub fn pending_suggestion(&self) -> Option<(usize, &Suggestion)> {
        let index = self.suggesting()?;
        let suggestion = self.replies[index].suggestion.as_ref()?;

        suggestion.unanswered().then_some((index, suggestion))
    }

    /// The reply holding the suggestion the reviewer can apply or reject.
    fn pending_reply(&mut self) -> Option<&mut Reply> {
        let (index, _) = self.pending_suggestion()?;

        self.replies.get_mut(index)
    }

    /// Record the latest suggestion in the thread as unanswered again, when the
    /// reviewer rejected it.
    ///
    /// An applied suggestion stays applied: its replacement is in the file.
    pub(crate) fn unreject(&mut self) {
        let Some(index) = self.suggesting() else {
            return;
        };
        if let Some(suggestion) = &mut self.replies[index].suggestion
            && suggestion.rejected_at.take().is_some()
        {
            suggestion.told = None;
        }
    }

    /// Clear the reported pass marker of every answer assigned to a pass in
    /// `unread`, because those passes ended before the assistant read them.
    pub(crate) fn clear_suggestions_told(&mut self, unread: &[u32]) {
        for suggestion in self.suggestions_mut() {
            if suggestion.told.is_some_and(|pass| unread.contains(&pass)) {
                suggestion.told = None;
            }
        }
    }

    /// Mark every suggestion the reviewer answered, whose answer no pass has
    /// reported, as reported in pass `number`.
    pub(crate) fn mark_suggestions_told(&mut self, number: u32) {
        for suggestion in self.suggestions_mut() {
            if !suggestion.unanswered() && suggestion.told.is_none() {
                suggestion.told = Some(number);
            }
        }
    }

    /// Return the suggestions whose answers pass `number` reports to the
    /// assistant.
    pub fn suggestions_told_in(&self, number: u32) -> impl Iterator<Item = &Suggestion> {
        self.replies
            .iter()
            .filter_map(|reply| reply.suggestion.as_ref())
            .filter(move |suggestion| suggestion.told == Some(number))
    }

    /// Every suggestion in the thread.
    fn suggestions_mut(&mut self) -> impl Iterator<Item = &mut Suggestion> {
        self.replies
            .iter_mut()
            .filter_map(|reply| reply.suggestion.as_mut())
    }
}

impl Review {
    /// The suggestion waiting for the reviewer's answer on comment `number`.
    ///
    /// Refused for a comment that isn't open or holds a draft reply, since
    /// answering a suggestion resolves its comment, and for one with no
    /// suggestion waiting.
    pub fn pending_suggestion(&self, number: u32) -> Result<&Suggestion, Refusal> {
        self.writable()?;
        let comment = self.comment(number)?;
        comment.open()?;
        if comment.draft_reply.is_some() {
            return Err(Refusal::Comment(number, Why::DraftReply));
        }

        comment
            .pending_suggestion()
            .map(|(_, suggestion)| suggestion)
            .ok_or(Refusal::Suggestion(number, Unanswerable::Missing))
    }

    /// Record that the reviewer applied the suggestion waiting on comment
    /// `number` at `at`, and resolve the comment.
    ///
    /// `change` is where the replacement stands in the version recorded after
    /// it was written, which becomes the change of the reply that suggested it;
    /// `None` for a suggestion that deleted its text.
    pub fn apply_suggestion(
        &mut self,
        number: u32,
        at: DateTime<Utc>,
        change: Option<Anchor>,
    ) -> Result<(), Refusal> {
        self.pending_suggestion(number)?;
        let comment = self.comment_mut(number)?;
        if let Some(reply) = comment.pending_reply() {
            reply.change = change;
            if let Some(suggestion) = &mut reply.suggestion {
                suggestion.applied_at = Some(at);
            }
        }
        comment.resolved_at = Some(at);

        Ok(())
    }

    /// Record that the reviewer rejected the suggestion waiting on comment
    /// `number` at `at`, and resolve the comment.
    pub fn reject_suggestion(&mut self, number: u32, at: DateTime<Utc>) -> Result<(), Refusal> {
        self.pending_suggestion(number)?;
        let comment = self.comment_mut(number)?;
        if let Some(suggestion) = comment
            .pending_reply()
            .and_then(|reply| reply.suggestion.as_mut())
        {
            suggestion.rejected_at = Some(at);
        }
        comment.resolved_at = Some(at);

        Ok(())
    }
}

#[cfg(test)]
#[path = "suggestion_tests.rs"]
mod tests;
