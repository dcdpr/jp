//! Moving a comment to other text of the review's files.
//!
//! A draft of the reviewer's own moves without a trace: its anchor is
//! rewritten, as an edit would.
//! A sent comment, and a delegated review's proposal the reviewer endorsed,
//! keep the record of each move in their thread ([`Move`]), where it sits among
//! the replies, so the reviewer and the assistant both see that the comment is
//! about other text than the one its author wrote it on.
//! A move on its own sends nothing: the next pass that sends the comment for
//! another reason says where the reviewer moved it.
//! The assistant moves a sent comment too, when its edits carried the text
//! elsewhere, and the thread records that as well.
//!
//! A suggestion doesn't move: its replacement text is for the text it was
//! written on, and applying it elsewhere would replace other text with it.

use std::mem;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    anchor::{Anchor, Target},
    model::{Comment, Refusal, Review, Role, Status, Why},
};

/// A sent comment moved from one range to another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Move {
    /// What the comment was on before the move.
    pub from: Anchor,

    /// Who moved it.
    pub role: Role,
    pub author: String,
    pub created_at: DateTime<Utc>,

    /// How many replies the thread held when the comment moved, which places
    /// the move among them.
    pub after: usize,

    /// The pass whose message first said where the reviewer moved the comment;
    /// `None` until a pass sends the comment after the move, and for the
    /// assistant's own moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<u32>,
}

/// What a move did with the comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moved {
    /// A draft's anchor was rewritten.
    Draft,

    /// A sent comment moved, and its thread records it.
    Sent,

    /// The comment is on that text already.
    Unchanged,
}

impl Review {
    /// Move comment `number`, on a range of a file, to the range `to`, as
    /// `author` in `role` does.
    ///
    /// A resolved comment has to be reopened first, and a proposal endorsed
    /// first.
    /// Only the reviewer moves a draft, which the assistant hasn't seen.
    pub fn move_comment(
        &mut self,
        number: u32,
        to: Anchor,
        (role, author): (Role, String),
        at: DateTime<Utc>,
    ) -> Result<Moved, Refusal> {
        self.writable()?;
        if !matches!(to.target, Target::Range(..)) {
            return Err(Refusal::MoveWithoutRange);
        }

        let comment = self.comment_mut(number)?;
        comment.movable()?;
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
    /// Refuse to move a comment that isn't open or a draft, that suggests
    /// replacement text, or that is on no range.
    fn movable(&self) -> Result<(), Refusal> {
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

    /// Record that pass `number` sends the comment, and so tells the assistant
    /// of each move the reviewer made that no earlier pass told it of.
    ///
    /// A move made while an earlier pass ran was in none of their messages,
    /// whatever the assistant replied since.
    pub(crate) fn tell_moves(&mut self, number: u32) {
        for found in &mut self.moves {
            if found.role == Role::Reviewer && found.told.is_none() {
                found.told = Some(number);
            }
        }
    }

    /// The moves pass `number` tells the assistant of.
    pub fn moves_told_in(&self, number: u32) -> impl Iterator<Item = &Move> {
        self.moves
            .iter()
            .filter(move |found| found.told == Some(number))
    }
}

#[cfg(test)]
#[path = "moves_tests.rs"]
mod tests;
