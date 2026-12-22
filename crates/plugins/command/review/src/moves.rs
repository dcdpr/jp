//! Re-anchoring comments to a different range in the review's tracked files.
//!
//! Moving a reviewer's draft updates its anchor in place with no history.
//! Moving a sent comment or an endorsed proposal records a [`Move`] entry in
//! the thread so both the reviewer and the assistant see the previous anchor.
//!
//! A move does not trigger a pass on its own; the next pass that includes the
//! comment reports any unnotified reviewer moves to the assistant.
//! The assistant can also move sent comments when its edits relocate the
//! passage.
//!
//! Suggestions cannot be moved because their replacement text targets the
//! original range.
//!
//! A delegated review's proposed reply has the anchor of the thread it replies
//! in, and a pass sends it into that thread: moving it moves the thread, and a
//! thread's proposed replies move with it.

use std::mem;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    anchor::{Anchor, Target},
    model::{Comment, Refusal, Review, Role, Status, Why},
};

/// A recorded move of a sent comment from one range to another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Move {
    /// Anchor before the move.
    pub from: Anchor,

    pub role: Role,
    pub author: String,
    pub created_at: DateTime<Utc>,

    /// Number of replies in the thread when the move occurred, used to
    /// interleave moves chronologically among replies.
    pub after: usize,

    /// Pass number that first reported this reviewer move to the assistant.
    /// `None` until a pass includes the comment, and always `None` for
    /// assistant-initiated moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<u32>,
}

/// Outcome of moving a comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moved {
    /// Draft anchor updated in place.
    Draft,

    /// Sent comment moved and recorded in its thread.
    Sent,

    /// Comment is already anchored to the target range.
    Unchanged,
}

impl Review {
    /// Move range-anchored comment `number` to `to` on behalf of `(role,
    /// author)`; for a proposed reply, the thread it replies in.
    ///
    /// Resolved comments must be reopened first, and pending proposals must be
    /// endorsed first.
    /// Only the reviewer can move a draft.
    /// The proposed replies in the moved comment's thread take its new anchor.
    pub fn move_comment(
        &mut self,
        number: u32,
        to: Anchor,
        who: (Role, String),
        at: DateTime<Utc>,
    ) -> Result<Moved, Refusal> {
        self.writable()?;
        if !matches!(to.target, Target::Range(..)) {
            return Err(Refusal::MoveWithoutRange);
        }

        let number = self.comment(number)?.reply_to.unwrap_or(number);
        let moved = self.move_one(number, to, who, at)?;
        let anchor = self.comment(number)?.content.anchor.clone();
        for reply in self
            .comments
            .iter_mut()
            .filter(|comment| comment.reply_to == Some(number))
        {
            reply.content.anchor = anchor.clone();
        }

        Ok(moved)
    }

    /// Move comment `number`, which replies in no thread, to `to`.
    fn move_one(
        &mut self,
        number: u32,
        to: Anchor,
        (role, author): (Role, String),
        at: DateTime<Utc>,
    ) -> Result<Moved, Refusal> {
        let comment = self.comment_mut(number)?;
        comment.check_movable()?;
        if role == Role::Assistant && comment.status() == Status::Draft {
            return Err(Refusal::Comment(number, Why::Draft));
        }
        if comment.content.anchor == to {
            return Ok(Moved::Unchanged);
        }
        let from = mem::replace(&mut comment.content.anchor, to);
        if comment.status() == Status::Draft && comment.proposal.is_none() {
            return Ok(Moved::Draft);
        }

        comment.moves.push(Move {
            from,
            role,
            author,
            created_at: at,
            after: comment.replies.len(),
            told: None,
        });

        Ok(Moved::Sent)
    }
}

impl Comment {
    /// Validate that the comment is a draft or open, is not a suggestion, and
    /// is anchored to a range.
    fn check_movable(&self) -> Result<(), Refusal> {
        let why = match self.status() {
            Status::Proposed => Some(Why::Proposed),
            Status::Resolved | Status::Dismissed => Some(Why::Resolved),
            Status::Draft | Status::Open => None,
        };
        if let Some(why) = why {
            return Err(Refusal::Comment(self.number, why));
        }
        if self.content.suggestion.is_some() {
            return Err(Refusal::Comment(self.number, Why::Suggestion));
        }
        if !matches!(self.content.anchor.target, Target::Range(..)) {
            return Err(Refusal::MoveWithoutRange);
        }

        Ok(())
    }

    /// Mark the reviewer moves reported in one of the passes `unread` as not
    /// yet reported: those passes ended without the assistant reading their
    /// message.
    pub(crate) fn untell(&mut self, unread: &[u32]) {
        for entry in &mut self.moves {
            if entry.told.is_some_and(|pass| unread.contains(&pass)) {
                entry.told = None;
            }
        }
    }

    /// Mark all unnotified reviewer moves on this comment as reported in pass
    /// `number`.
    ///
    /// Moves made while an earlier pass was running were not in that pass's
    /// prompt, regardless of subsequent assistant replies.
    pub(crate) fn mark_moves_told(&mut self, number: u32) {
        for entry in &mut self.moves {
            if entry.role == Role::Reviewer && entry.told.is_none() {
                entry.told = Some(number);
            }
        }
    }

    /// Return the moves reported to the assistant in pass `number`.
    pub fn moves_told_in(&self, number: u32) -> impl Iterator<Item = &Move> {
        self.moves
            .iter()
            .filter(move |entry| entry.told == Some(number))
    }
}

#[cfg(test)]
#[path = "moves_tests.rs"]
mod tests;
