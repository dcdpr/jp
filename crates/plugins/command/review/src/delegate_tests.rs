use std::slice;

use pretty_assertions::assert_eq;

use super::*;
use crate::{
    anchor::{Anchor, Target},
    delegation::NewDelegation,
    model::{Comment, Content, Files, NewComment, Role, Status, Why},
};

/// A review with two proposals, #1 and #2, and a draft of the reviewer's, #3.
fn review() -> Review {
    let at = now();
    let mut review = Review::new("Review".to_owned(), "Jane".to_owned(), at, vec![
        "a.md".to_owned(),
    ]);
    review.record(
        Files::from([("a.md".to_owned(), Some("aaaa".to_owned()).into())]),
        None,
        at,
    );
    review
        .delegate(NewDelegation {
            profile: "rfd".to_owned(),
            author: "Jane".to_owned(),
            created_at: at,
            version: 1,
            message: None,
            round: None,
        })
        .unwrap();
    let comment = |body: &str| NewComment {
        role: Role::Reviewer,
        author: "Jane".to_owned(),
        created_at: at,
        content: Content {
            anchor: Anchor {
                version: 1,
                target: Target::Review,
            },
            body: body.to_owned(),
            suggestion: None,
            question: false,
        },
    };
    review.propose(1, comment("One.")).unwrap();
    review.propose(1, comment("Two.")).unwrap();
    review.add_comment(comment("Mine.")).unwrap();

    review
}

/// Answering every proposal leaves the reviewer's own draft alone, and puts the
/// note under each proposal answered.
#[test]
fn answering_every_proposal_leaves_the_reviewers_own_drafts() {
    let mut review = review();
    let at = now();
    let note = note_of("Jane".to_owned(), at, "Not now.");

    assert_eq!(
        answer_all(
            &mut review,
            None,
            Answer::Dismiss { share: false },
            at,
            Some(&note)
        ),
        Ok(vec![1, 2])
    );

    let statuses: Vec<Status> = review.comments.iter().map(Comment::status).collect();
    assert_eq!(statuses, [
        Status::Dismissed,
        Status::Dismissed,
        Status::Draft
    ]);
    assert_eq!(review.comments[0].replies, slice::from_ref(&note));
    assert_eq!(review.comments[2].replies, []);
}

#[test]
fn answering_is_all_or_nothing() {
    let mut review = review();
    let before = review.clone();

    assert_eq!(
        answer_all(&mut review, Some(&[1, 3]), Answer::Endorse, now(), None),
        Err(Refusal::Comment(3, Why::NotProposed))
    );
    assert_eq!(review, before);
}

#[test]
fn a_message_of_whitespace_is_none() {
    assert_eq!(
        Request::new(Some("rfd".to_owned()), Some("  \n".to_owned())),
        Request {
            profile: Some("rfd".to_owned()),
            message: None,
            round: None,
        }
    );
}
