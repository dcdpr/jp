use chrono::TimeZone as _;
use pretty_assertions::assert_eq;

use super::*;
use crate::{
    anchor::Target,
    model::{Content, Files, NewComment, Role, Status, Verdict},
    pass::{Ended, NewPass, Outcome},
};

const JANE: &str = "Jane Doe <jane@example.com>";

fn at(minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 28, 10, minute, 0).unwrap()
}

fn on(range: &str) -> Anchor {
    Anchor {
        version: 1,
        target: Target::Range("a.md".to_owned(), range.parse().unwrap()),
    }
}

fn pass(minute: u32) -> NewPass {
    NewPass {
        author: JANE.to_owned(),
        created_at: at(minute),
        version: 1,
        only: vec![],
        message: None,
        conversation: None,
        round: None,
    }
}

fn ended(minute: u32) -> Ended {
    Ended {
        outcome: Outcome::Completed,
        at: at(minute),
        version: Some(1),
        error: None,
        answer: None,
    }
}

fn answer(minute: u32, replacement: Option<&str>) -> Reply {
    let (verdict, suggestion) = match replacement {
        Some(replacement) => (
            Verdict::Suggest,
            Some(Suggestion::new(on("1:1-1:3"), replacement.to_owned())),
        ),
        None => (Verdict::Answered, None),
    };

    Reply {
        role: Role::Assistant,
        author: "jp".to_owned(),
        created_at: at(minute),
        body: "Like this.".to_owned(),
        verdict: Some(verdict),
        pass: None,
        change: None,
        reference: None,
        proposed: None,
        suggestion,
    }
}

fn review_with_suggestion() -> Review {
    let mut review = Review::new("Review".to_owned(), JANE.to_owned(), at(0), vec![
        "a.md".to_owned(),
    ]);
    review.record(
        Files::from([("a.md".to_owned(), Some("aaaa".to_owned()).into())]),
        None,
        at(0),
    );
    review
        .add_comment(NewComment {
            role: Role::Reviewer,
            author: JANE.to_owned(),
            created_at: at(1),
            content: Content {
                anchor: on("1"),
                body: "Is this right?".to_owned(),
                suggestion: None,
                question: false,
            },
        })
        .unwrap();
    review.submit(pass(2)).unwrap();
    review.answer(1, answer(3, Some("bb"))).unwrap();
    review.passes.end(1, ended(4));

    review
}

fn reply_and_pass(review: &mut Review, minute: u32, reply: Reply) {
    review
        .reply(1, JANE.to_owned(), at(minute), "Why not cc?".to_owned())
        .unwrap();
    let number = review.submit(pass(minute)).unwrap();
    review.answer(1, reply).unwrap();
    review.passes.end(number, ended(minute));
}

fn pending_replacement(review: &Review) -> Option<(usize, &str)> {
    review
        .comment(1)
        .unwrap()
        .pending_suggestion()
        .map(|(index, suggestion)| (index, suggestion.replacement.as_str()))
}

#[test]
fn the_latest_suggestion_in_a_thread_is_the_one_pending() {
    let mut review = review_with_suggestion();
    assert_eq!(pending_replacement(&review), Some((0, "bb")));

    reply_and_pass(&mut review, 5, answer(5, None));
    assert_eq!(
        pending_replacement(&review),
        Some((0, "bb")),
        "an explanation leaves the suggestion standing"
    );

    reply_and_pass(&mut review, 6, answer(6, Some("cc")));
    assert_eq!(pending_replacement(&review), Some((4, "cc")));
    assert_eq!(review.pending_suggestion(1).unwrap().replacement, "cc");
}

#[test]
fn applying_a_suggestion_resolves_its_comment() {
    let mut review = review_with_suggestion();
    let change = Anchor {
        version: 2,
        ..on("1:1-1:3")
    };

    review
        .apply_suggestion(1, at(5), Some(change.clone()))
        .unwrap();

    let comment = review.comment(1).unwrap();
    assert_eq!(comment.status(), Status::Resolved);
    assert_eq!(comment.resolved_at, Some(at(5)));
    assert_eq!(comment.replies[0].change, Some(change));
    assert_eq!(
        comment.replies[0]
            .suggestion
            .as_ref()
            .map(|found| (found.applied_at, found.rejected_at)),
        Some((Some(at(5)), None))
    );
    assert_eq!(comment.pending_suggestion(), None);
}

#[test]
fn rejecting_a_suggestion_resolves_its_comment_until_reopened() {
    let mut review = review_with_suggestion();

    review.reject_suggestion(1, at(5)).unwrap();

    let comment = review.comment(1).unwrap();
    assert_eq!(comment.status(), Status::Resolved);
    assert_eq!(comment.replies[0].change, None);
    assert_eq!(
        comment.replies[0]
            .suggestion
            .as_ref()
            .and_then(|found| found.rejected_at),
        Some(at(5))
    );
    assert_eq!(
        review.reject_suggestion(1, at(6)),
        Err(Refusal::Comment(1, Why::Resolved))
    );

    assert_eq!(review.comment_mut(1).unwrap().reopen(), Ok(true));
    assert_eq!(pending_replacement(&review), Some((0, "bb")));
}

#[test]
fn an_applied_suggestion_stays_applied_when_its_comment_reopens() {
    let mut review = review_with_suggestion();
    review.apply_suggestion(1, at(5), None).unwrap();

    assert_eq!(review.comment_mut(1).unwrap().reopen(), Ok(true));

    assert_eq!(
        review.apply_suggestion(1, at(6), None),
        Err(Refusal::Suggestion(1, SuggestionRefusal::Missing))
    );
    assert_eq!(
        review.reject_suggestion(1, at(6)),
        Err(Refusal::Suggestion(1, SuggestionRefusal::Missing))
    );
}

#[test]
fn a_suggestion_is_answered_only_where_one_waits() {
    let mut review = review_with_suggestion();
    review
        .add_comment(NewComment {
            role: Role::Assistant,
            author: "jp".to_owned(),
            created_at: at(5),
            content: Content {
                anchor: on("1"),
                body: "Also this.".to_owned(),
                suggestion: None,
                question: false,
            },
        })
        .unwrap();
    review
        .reply(1, JANE.to_owned(), at(6), "Why not cc?".to_owned())
        .unwrap();
    let before = review.clone();

    assert_eq!(
        review.apply_suggestion(1, at(7), None),
        Err(Refusal::Comment(1, Why::DraftReply))
    );
    assert_eq!(
        review.reject_suggestion(1, at(7)),
        Err(Refusal::Comment(1, Why::DraftReply))
    );
    assert_eq!(
        review.reject_suggestion(2, at(7)),
        Err(Refusal::Suggestion(2, SuggestionRefusal::Missing))
    );
    assert_eq!(review, before);
}

#[test]
fn the_next_pass_whose_turn_runs_reports_an_answer() {
    let told_in = |review: &Review, number: u32| {
        review
            .comment(1)
            .unwrap()
            .suggestions_told_in(number)
            .count()
    };
    let message = |minute: u32| NewPass {
        message: Some("Go on.".to_owned()),
        ..pass(minute)
    };
    let mut review = review_with_suggestion();
    review.reject_suggestion(1, at(5)).unwrap();

    let failed = review.submit(message(6)).unwrap();
    assert_eq!(told_in(&review, failed), 1);
    review.passes.end(failed, Ended {
        outcome: Outcome::Failed,
        version: None,
        ..ended(6)
    });

    let ran = review.submit(message(7)).unwrap();
    assert_eq!((told_in(&review, failed), told_in(&review, ran)), (0, 1));
    review.passes.end(ran, ended(7));

    let later = review.submit(message(8)).unwrap();
    assert_eq!((told_in(&review, ran), told_in(&review, later)), (1, 0));
    review.passes.end(later, ended(8));

    review.comment_mut(1).unwrap().reopen().unwrap();
    review.apply_suggestion(1, at(9), None).unwrap();
    let last = review.submit(message(10)).unwrap();
    assert_eq!((told_in(&review, ran), told_in(&review, last)), (0, 1));
}

#[test]
fn a_suggestion_round_trips_through_review_json() {
    let mut review = review_with_suggestion();
    review.reject_suggestion(1, at(5)).unwrap();

    let written = serde_json::to_value(&review).unwrap();
    let reply = &written["comments"][0]["replies"][0];
    assert_eq!(reply["verdict"], "suggest");
    assert_eq!(
        reply["suggestion"],
        serde_json::json!({
            "anchor": { "version": 1, "path": "a.md", "range": "1:1-1:3" },
            "replacement": "bb",
            "rejected_at": "2026-12-28T10:05:00Z",
        })
    );
    assert_eq!(serde_json::from_value::<Review>(written).unwrap(), review);
}
