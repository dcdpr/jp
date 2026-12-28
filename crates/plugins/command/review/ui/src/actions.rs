//! What a reviewer can do with a comment, and which comments the next pass
//! sends.

use jp_review_api::{Comment, Role, Status};

/// Something a comment's card offers to do with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Change a draft comment.
    Edit,

    /// Delete a draft comment.
    Withdraw,

    /// Move a range-anchored comment to a newly selected range.
    Move,

    /// Move an outdated comment onto the replacement lines shown in its diff.
    MoveOntoChange,

    /// Write a reply to a sent comment, which the next pass sends.
    Reply,

    /// Change the draft reply on a sent comment.
    EditReply,

    /// Delete the draft reply on a sent comment.
    WithdrawReply,

    /// Close a sent comment.
    Resolve,

    /// Open a resolved comment again.
    Reopen,

    /// Endorse a delegated review's proposal, with an optional note, for the
    /// next pass to send.
    Endorse,

    /// Refer a delegated review's proposal to the assistant, with an optional
    /// note, for it to evaluate before anything changes.
    Refer,

    /// Dismiss a delegated review's proposal, with an optional note.
    Dismiss,
}

impl Action {
    /// The action's button label.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Edit => "Edit",
            Self::Withdraw => "Withdraw",
            Self::Move => "Move",
            Self::MoveOntoChange => "Move onto the new text",
            Self::Reply => "Reply",
            Self::EditReply => "Edit reply",
            Self::WithdrawReply => "Withdraw reply",
            Self::Resolve => "Resolve",
            Self::Reopen => "Reopen",
            Self::Endorse => "Endorse",
            Self::Refer => "Refer",
            Self::Dismiss => "Dismiss",
        }
    }
}

/// What a card offers to do with `comment`: endorse, refer, or dismiss a
/// proposal; edit or withdraw a draft of the reviewer's own; reply, or edit or
/// withdraw the draft reply, on a sent one, and resolve it; and open a resolved
/// or dismissed one again.
/// Draft and open range-anchored comments can also be moved (including endorsed
/// proposals), unless they are suggestions; moving a proposed reply moves its
/// thread ([`move_target`]).
///
/// An answered proposal from a delegated review waits for the next pass as
/// written: its body cannot be edited, though its anchor can still be moved.
#[must_use]
pub fn actions(comment: &Comment) -> Vec<Action> {
    let mut actions = match (comment.status, comment.draft_reply.is_some()) {
        (Status::Proposed, _) => vec![Action::Endorse, Action::Refer, Action::Dismiss],
        (Status::Draft, _) if comment.proposal.is_some() => vec![],
        (Status::Draft, _) => vec![Action::Edit, Action::Withdraw],
        (Status::Open, false) => vec![Action::Reply, Action::Resolve],
        (Status::Open, true) => vec![Action::EditReply, Action::WithdrawReply, Action::Resolve],
        (Status::Resolved | Status::Dismissed, _) => vec![Action::Reopen],
    };
    if movable(comment) {
        actions.push(Action::Move);
    }

    actions
}

/// Return whether `comment` can be moved: a draft or open range-anchored
/// comment that is not a suggestion.
fn movable(comment: &Comment) -> bool {
    comment.anchor.range.is_some()
        && comment.suggestion.is_none()
        && matches!(comment.status, Status::Draft | Status::Open)
}

/// Return the comment number that moving `comment` re-anchors: the parent
/// thread for a proposed reply, or `comment` itself otherwise.
#[must_use]
pub fn move_target(comment: &Comment) -> Option<u32> {
    comment.reply_to.or_else(|| number(comment))
}

/// Return the numbers of proposed replies in `comments` whose parent thread
/// cannot be moved, so their cards omit the Move button.
#[must_use]
pub fn unmovable_replies(comments: &[Comment]) -> Vec<u32> {
    comments
        .iter()
        .filter(|comment| {
            comment.reply_to.is_some_and(|thread| {
                !comments
                    .iter()
                    .any(|found| number(found) == Some(thread) && movable(found))
            })
        })
        .filter_map(number)
        .collect()
}

/// The number of `comment` in its review: `3` of `R-1h4k2m9#3`.
#[must_use]
pub fn number(comment: &Comment) -> Option<u32> {
    comment.id.rsplit_once('#')?.1.parse().ok()
}

/// Whether the next pass sends `comment`: it is a draft, holds a draft reply,
/// or the reviewer wrote in it last.
#[must_use]
pub fn awaits_assistant(comment: &Comment) -> bool {
    let last = comment
        .replies
        .last()
        .map_or(comment.role, |reply| reply.role);

    match comment.status {
        Status::Resolved | Status::Proposed | Status::Dismissed => false,
        Status::Draft => true,
        Status::Open => comment.draft_reply.is_some() || last == Role::Reviewer,
    }
}

/// How many of `comments` the next pass sends.
#[must_use]
pub fn pending(comments: &[Comment]) -> usize {
    comments
        .iter()
        .filter(|comment| awaits_assistant(comment))
        .count()
}

/// How many of `comments` are proposals waiting for the reviewer's answer,
/// which hold the next pass back.
#[must_use]
pub fn proposals(comments: &[Comment]) -> usize {
    comments
        .iter()
        .filter(|comment| comment.status == Status::Proposed)
        .count()
}

#[cfg(test)]
#[path = "actions_tests.rs"]
mod tests;
