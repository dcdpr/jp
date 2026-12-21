use chrono::TimeZone as _;
use pretty_assertions::assert_eq;

use super::*;
use crate::{
    delegation::Proposal,
    model::{Content, Files, NewComment, Reply},
    text::Range,
};

const JANE: &str = "Jane Doe <jane@example.com>";

fn jane() -> (Role, String) {
    (Role::Reviewer, JANE.to_owned())
}

fn assistant() -> (Role, String) {
    (Role::Assistant, "jp".to_owned())
}

fn at(minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 20, 10, minute, 0).unwrap()
}

fn on(range: &str) -> Anchor {
    Anchor {
        version: 1,
        target: Target::Range("a.md".to_owned(), range.parse::<Range>().unwrap()),
    }
}

/// A review of `a.md` holding comment 1, the reviewer's, on line 2.
fn review() -> Review {
    let mut review = Review::new("Review of a.md".to_owned(), JANE.to_owned(), at(0), vec![
        "a.md".to_owned(),
    ]);
    review.record(
        Files::from([("a.md".to_owned(), Some("aaaa".to_owned()))]),
        None,
        at(0),
    );
    review
        .add_comment(NewComment {
            role: Role::Reviewer,
            author: JANE.to_owned(),
            created_at: at(1),
            content: Content {
                anchor: on("2"),
                body: "Too long.".to_owned(),
                suggestion: None,
                question: false,
            },
        })
        .unwrap();

    review
}

/// [`review`], comment 1 sent by pass 1.
fn sent() -> Review {
    let mut review = review();
    review.comment_mut(1).unwrap().pass = Some(1);

    review
}

fn reply(role: Role) -> Reply {
    Reply {
        role,
        author: JANE.to_owned(),
        created_at: at(2),
        body: "Done.".to_owned(),
        verdict: None,
        pass: None,
        change: None,
        reference: None,
        proposed: None,
    }
}

#[test]
fn a_draft_moves_without_a_trace() {
    let mut review = review();

    assert_eq!(
        review.move_comment(1, on("5-6"), jane(), at(3)),
        Ok(Moved::Draft)
    );

    let comment = review.comment(1).unwrap();
    assert_eq!(comment.content.anchor, on("5-6"));
    assert_eq!(comment.moves, []);
}

#[test]
fn a_sent_comment_records_where_it_was_among_its_replies() {
    let mut review = sent();
    review.comment_mut(1).unwrap().replies = vec![reply(Role::Assistant)];

    assert_eq!(
        review.move_comment(1, on("5-6"), jane(), at(3)),
        Ok(Moved::Sent)
    );

    let comment = review.comment(1).unwrap();
    assert_eq!(comment.content.anchor, on("5-6"));
    assert_eq!(comment.moves, [Move {
        from: on("2"),
        role: Role::Reviewer,
        author: JANE.to_owned(),
        created_at: at(3),
        after: 1,
    }]);
}

/// A move alone gives the assistant nothing to answer.
#[test]
fn a_move_does_not_send_the_comment() {
    let mut review = sent();
    review.comment_mut(1).unwrap().replies = vec![reply(Role::Assistant)];

    review.move_comment(1, on("5-6"), jane(), at(3)).unwrap();

    assert!(!review.comment(1).unwrap().awaits_assistant());
}

#[test]
fn moving_onto_the_same_text_changes_nothing() {
    let mut review = sent();

    assert_eq!(
        review.move_comment(1, on("2"), jane(), at(3)),
        Ok(Moved::Unchanged)
    );
    assert_eq!(review.comment(1).unwrap().moves, []);
}

#[test]
fn a_resolved_comment_is_reopened_before_it_moves() {
    let mut review = sent();
    review.comment_mut(1).unwrap().resolved_at = Some(at(2));

    assert_eq!(
        review.move_comment(1, on("5"), jane(), at(3)),
        Err(Refusal::Comment(1, Why::Resolved))
    );
}

#[test]
fn a_comment_moves_from_a_range_to_a_range() {
    let mut review = review();
    let whole = Anchor {
        version: 1,
        target: Target::File("a.md".to_owned()),
    };

    assert_eq!(
        review.move_comment(1, whole.clone(), jane(), at(3)),
        Err(Refusal::MoveWithoutRange)
    );

    review.comment_mut(1).unwrap().content.anchor = whole;
    assert_eq!(
        review.move_comment(1, on("5"), jane(), at(3)),
        Err(Refusal::MoveWithoutRange)
    );
}

/// The next pass tells the assistant of the moves it hasn't seen: those made
/// since it last wrote in the comment.
#[test]
fn the_moves_unanswered_are_those_since_the_assistant_last_wrote() {
    let mut review = sent();
    review.move_comment(1, on("3"), jane(), at(3)).unwrap();
    review.comment_mut(1).unwrap().replies = vec![reply(Role::Assistant)];
    review.move_comment(1, on("4"), jane(), at(4)).unwrap();

    let unanswered: Vec<_> = review
        .comment(1)
        .unwrap()
        .unanswered_moves()
        .map(|found| found.from.clone())
        .collect();

    assert_eq!(unanswered, [on("3")]);
}

/// A delegated review wrote its proposal on the text it was on: the reviewer
/// moves it once endorsed, on the record, and not while it waits for an answer.
#[test]
fn an_endorsed_proposal_moves_on_the_record() {
    let mut review = review();
    review.comment_mut(1).unwrap().proposal = Some(Proposal {
        delegation: 1,
        endorsed_at: None,
        dismissed_at: None,
        shared: false,
        notes_from: 0,
    });

    assert_eq!(
        review.move_comment(1, on("5"), jane(), at(3)),
        Err(Refusal::Comment(1, Why::Proposed))
    );

    review
        .comment_mut(1)
        .unwrap()
        .proposal
        .as_mut()
        .unwrap()
        .endorsed_at = Some(at(2));
    assert_eq!(
        review.move_comment(1, on("5"), jane(), at(3)),
        Ok(Moved::Sent)
    );
    assert_eq!(review.comment(1).unwrap().moves, [Move {
        from: on("2"),
        role: Role::Reviewer,
        author: JANE.to_owned(),
        created_at: at(3),
        after: 0,
    }]);
}

/// A draft is the reviewer's until a pass sends it, and the assistant hasn't
/// seen it.
#[test]
fn the_assistant_does_not_move_a_draft() {
    let mut review = review();

    assert_eq!(
        review.move_comment(1, on("5"), assistant(), at(3)),
        Err(Refusal::Comment(1, Why::Draft))
    );
    assert_eq!(review.comment(1).unwrap().content.anchor, on("2"));
}

/// The thread records the assistant's move, and the next pass doesn't tell the
/// assistant of its own move.
#[test]
fn the_assistant_moves_a_sent_comment_on_the_record() {
    let mut review = sent();

    assert_eq!(
        review.move_comment(1, on("5"), assistant(), at(3)),
        Ok(Moved::Sent)
    );

    let comment = review.comment(1).unwrap();
    assert_eq!(comment.moves, [Move {
        from: on("2"),
        role: Role::Assistant,
        author: "jp".to_owned(),
        created_at: at(3),
        after: 0,
    }]);
    assert_eq!(comment.unanswered_moves().count(), 0);
}
