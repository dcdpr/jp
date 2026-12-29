//! Assistant-suggested replacements carried on replies.
//!
//! A reply with the verdict `suggest` stores a [`Suggestion`] in `review.json`:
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
//! Suggestions do not modify workspace files when recorded.
//! The reviewer acts on the latest suggestion in a comment thread: applying it
//! writes the replacement to the file, rejecting it leaves the file unchanged,
//! and either resolves the comment.
//! Replying in the thread leaves the suggestion pending, and a later assistant
//! reply carrying a suggestion supersedes it.
//!
//! Because applying or rejecting a suggestion resolves its comment, subsequent
//! passes do not resend the thread.
//! Instead, the next pass reports the outcome under `## Your suggestions` and
//! records that pass number in `told`.
//!
//! This module defines the data model and state transitions;
//! [`crate::suggested`] writes the replacement to disk.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    anchor::Anchor,
    id::CommentRef,
    model::{Comment, Refusal, Reply, Review, Why},
};

/// Replacement text suggested by the assistant for a file range, together with
/// its resolution state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    /// Target range for the replacement in the version recorded when the
    /// assistant replied.
    pub anchor: Anchor,

    /// Replacement text for the range, or an empty string to delete it.
    pub replacement: String,

    /// Timestamp when the reviewer applied the suggestion to the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_at: Option<DateTime<Utc>>,

    /// Timestamp when the reviewer rejected the suggestion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejected_at: Option<DateTime<Utc>>,

    /// Pass number that reported the reviewer's decision to the assistant, or
    /// `None` if unreported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<u32>,
}

/// Reason an assistant suggestion on a comment cannot be applied or rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionRefusal {
    /// The comment has no pending suggestion to apply or reject.
    Missing,

    /// The target text changed after the assistant created the suggestion.
    Outdated,
}

impl SuggestionRefusal {
    /// Format the user-facing refusal message for `comment`.
    pub fn message(self, comment: CommentRef) -> String {
        match self {
            Self::Missing => {
                format!("{comment} has no pending suggestion to apply or reject.")
            }
            Self::Outdated => format!(
                "The text targeted by the suggestion on {comment} has changed since it was \
                 suggested; reply in the thread to ask for a new suggestion."
            ),
        }
    }
}

impl Suggestion {
    /// Create a pending suggestion replacing `anchor` with `replacement`.
    pub fn new(anchor: Anchor, replacement: String) -> Self {
        Self {
            anchor,
            replacement,
            applied_at: None,
            rejected_at: None,
            told: None,
        }
    }

    /// Return whether the suggestion has neither been applied nor rejected.
    fn is_pending(&self) -> bool {
        self.applied_at.is_none() && self.rejected_at.is_none()
    }
}

impl Comment {
    /// Return the index of the latest reply carrying a suggestion.
    fn latest_suggestion_index(&self) -> Option<usize> {
        self.replies
            .iter()
            .rposition(|reply| reply.suggestion.is_some())
    }

    /// Return the index and reference of the pending suggestion on this
    /// comment, if the latest suggestion in the thread is still unanswered.
    ///
    /// Any earlier suggestion in the thread is superseded by the latest one.
    pub fn pending_suggestion(&self) -> Option<(usize, &Suggestion)> {
        let index = self.latest_suggestion_index()?;
        let suggestion = self.replies[index].suggestion.as_ref()?;

        suggestion.is_pending().then_some((index, suggestion))
    }

    /// Return a mutable reference to the reply carrying the pending suggestion.
    fn pending_suggestion_reply_mut(&mut self) -> Option<&mut Reply> {
        let (index, _) = self.pending_suggestion()?;

        self.replies.get_mut(index)
    }

    /// Restore the latest suggestion to pending status if it was rejected.
    ///
    /// Applied suggestions stay applied because their replacement is already
    /// written to the file.
    pub(crate) fn clear_suggestion_rejection(&mut self) {
        let Some(index) = self.latest_suggestion_index() else {
            return;
        };
        if let Some(suggestion) = &mut self.replies[index].suggestion
            && suggestion.rejected_at.take().is_some()
        {
            suggestion.told = None;
        }
    }

    /// Clear `told` for any suggestion whose outcome was assigned to a pass in
    /// `unread` (passes that ended before the assistant read them).
    pub(crate) fn clear_suggestions_told(&mut self, unread: &[u32]) {
        for suggestion in self.suggestions_mut() {
            if suggestion.told.is_some_and(|pass| unread.contains(&pass)) {
                suggestion.told = None;
            }
        }
    }

    /// Record pass `number` as having reported every applied or rejected
    /// suggestion that has not yet been reported.
    pub(crate) fn mark_suggestions_told(&mut self, number: u32) {
        for suggestion in self.suggestions_mut() {
            if !suggestion.is_pending() && suggestion.told.is_none() {
                suggestion.told = Some(number);
            }
        }
    }

    /// Return the suggestions whose outcomes are reported in pass `number`.
    pub fn suggestions_told_in(&self, number: u32) -> impl Iterator<Item = &Suggestion> {
        self.replies
            .iter()
            .filter_map(|reply| reply.suggestion.as_ref())
            .filter(move |suggestion| suggestion.told == Some(number))
    }

    fn suggestions_mut(&mut self) -> impl Iterator<Item = &mut Suggestion> {
        self.replies
            .iter_mut()
            .filter_map(|reply| reply.suggestion.as_mut())
    }
}

impl Review {
    /// Return the pending suggestion on comment `number`.
    ///
    /// Returns a refusal if the review is closed, the comment is not open, the
    /// comment has a draft reply (since answering a suggestion resolves the
    /// comment), or the comment has no pending suggestion.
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
            .ok_or(Refusal::Suggestion(number, SuggestionRefusal::Missing))
    }

    /// Record that the reviewer applied the pending suggestion on comment
    /// `number` at `at`, and resolve the comment.
    ///
    /// `change` is the anchor of the written replacement in the new version
    /// (stored on the suggesting reply), or `None` if the suggestion deleted
    /// its target text.
    pub fn apply_suggestion(
        &mut self,
        number: u32,
        at: DateTime<Utc>,
        change: Option<Anchor>,
    ) -> Result<(), Refusal> {
        self.pending_suggestion(number)?;
        let comment = self.comment_mut(number)?;
        if let Some(reply) = comment.pending_suggestion_reply_mut() {
            reply.change = change;
            if let Some(suggestion) = &mut reply.suggestion {
                suggestion.applied_at = Some(at);
            }
        }
        comment.resolved_at = Some(at);

        Ok(())
    }

    /// Record that the reviewer rejected the pending suggestion on comment
    /// `number` at `at`, and resolve the comment.
    pub fn reject_suggestion(&mut self, number: u32, at: DateTime<Utc>) -> Result<(), Refusal> {
        self.pending_suggestion(number)?;
        let comment = self.comment_mut(number)?;
        if let Some(suggestion) = comment
            .pending_suggestion_reply_mut()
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
