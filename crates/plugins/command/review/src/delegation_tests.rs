use chrono::TimeZone as _;
use pretty_assertions::assert_eq;

use super::*;
use crate::{
    anchor::{Anchor, Target},
    model::{Content, Edit, Files, Verdict},
    pass::NewPass,
};

fn at(minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 8, 10, minute, 0).unwrap()
}

const JANE: &str = "Jane Doe <jane@example.com>";

/// A review of one file, with one version.
fn review() -> Review {
    let mut review = Review::new("Review of a.md".to_owned(), JANE.to_owned(), at(0), vec![
        "a.md".to_owned(),
    ]);
    review.record(
        Files::from([("a.md".to_owned(), Some("aaaa".to_owned()).into())]),
        None,
        at(0),
    );

    review
}

fn delegation(profile: &str) -> NewDelegation {
    NewDelegation {
        profile: profile.to_owned(),
        author: JANE.to_owned(),
        created_at: at(1),
        version: 1,
        message: None,
        round: None,
    }
}

fn finding(body: &str) -> NewComment {
    NewComment {
        role: Role::Assistant,
        author: "whoever the tool says".to_owned(),
        created_at: at(2),
        content: Content {
            anchor: Anchor {
                version: 1,
                target: Target::Review,
            },
            body: body.to_owned(),
            suggestion: None,
            question: false,
        },
    }
}

fn ended(at: DateTime<Utc>) -> Ended {
    Ended {
        outcome: Outcome::Completed,
        at,
        version: Some(1),
        error: None,
        answer: None,
    }
}

/// A review with delegated review 1 of `rfd` running in `jp-c1`, and one
/// proposal from it, #1.
fn proposing() -> Review {
    let mut review = review();
    review.delegate(delegation("rfd")).unwrap();
    review.delegations.created(1, "jp-c1");
    review.propose(1, finding("This is wrong.")).unwrap();

    review
}

fn note(body: &str, minute: u32) -> Reply {
    Reply {
        role: Role::Reviewer,
        author: JANE.to_owned(),
        created_at: at(minute),
        body: body.to_owned(),
        verdict: None,
        pass: None,
        change: None,
        reference: None,
        proposed: None,
        suggestion: None,
    }
}

/// A proposal sits on the reviewer's side of the review, written as the author
/// the tool names, the delegate's profile, and waits for the reviewer's answer.
#[test]
fn a_proposal_is_the_delegates_comment_waiting_for_an_answer() {
    let review = proposing();
    let comment = review.comment(1).unwrap();

    assert_eq!(comment.role, Role::Reviewer);
    assert_eq!(comment.author, "whoever the tool says");
    assert_eq!(comment.status(), Status::Proposed);
    assert_eq!(
        comment.proposal,
        Some(Proposal {
            delegation: 1,
            notes_from: 0,
            endorsed_at: None,
            referred_at: None,
            dismissed_at: None,
            shared: false,
            edit: false,
            automation: None,
        })
    );
    assert_eq!(review.proposals(), [1]);
    assert!(!comment.awaits_assistant());
}

#[test]
fn only_the_running_delegated_review_proposes() {
    let mut review = proposing();

    assert_eq!(
        review.propose(2, finding("Also.")),
        Err(Refusal::NotDelegating(2))
    );

    review.delegations.end(1, ended(at(3)));
    assert_eq!(
        review.propose(1, finding("Late.")),
        Err(Refusal::NotDelegating(1))
    );
}

/// A proposal is anchored where its conversation's turn runs, which the tool
/// checks by conversation.
#[test]
fn the_proposing_conversation_is_the_running_delegated_reviews() {
    let mut review = proposing();

    assert_eq!(
        review
            .delegations
            .proposing("jp-c1")
            .map(|found| found.number),
        Some(1)
    );
    assert_eq!(review.delegations.proposing("jp-c2"), None);
    assert_eq!(review.delegations.proposing(""), None);

    review.delegations.end(1, ended(at(3)));
    assert_eq!(review.delegations.proposing("jp-c1"), None);
    assert!(review.delegations.delegates_in("jp-c1"));
    assert!(!review.delegations.delegates_in("jp-c2"));
}

/// Endorsing a proposal readies it for the next pass, with the reviewer's note
/// in its thread; it keeps its author and text.
#[test]
fn endorsing_a_proposal_readies_it_for_the_next_pass() {
    let mut review = proposing();

    review
        .answer_proposal(1, Answer::Endorse, at(4), Some(note("And say why.", 4)))
        .unwrap();

    let comment = review.comment(1).unwrap();
    assert_eq!(comment.status(), Status::Draft);
    assert!(comment.awaits_assistant());
    assert_eq!(comment.author, "whoever the tool says");
    assert_eq!(comment.replies, [note("And say why.", 4)]);
    assert_eq!(
        comment
            .proposal
            .as_ref()
            .and_then(|found| found.endorsed_at),
        Some(at(4))
    );
    assert_eq!(review.proposals(), Vec::<u32>::new());
    assert_eq!(
        review.answer_proposal(1, Answer::Endorse, at(5), None),
        Err(Refusal::Comment(1, Why::NotProposed))
    );
}

/// A referred proposal goes with the next pass, with the reviewer's note, as an
/// endorsed one does, and records that the reviewer referred it.
#[test]
fn a_referred_proposal_goes_with_the_next_pass() {
    let mut review = proposing();
    review.delegations.end(1, ended(at(3)));

    review
        .answer_proposal(
            1,
            Answer::Refer { edit: false },
            at(4),
            Some(note("Is this right?", 4)),
        )
        .unwrap();

    let comment = review.comment(1).unwrap();
    assert_eq!(comment.status(), Status::Draft);
    assert!(comment.awaits_assistant());
    assert_eq!(
        comment.proposal,
        Some(Proposal {
            delegation: 1,
            notes_from: 0,
            endorsed_at: None,
            referred_at: Some(at(4)),
            dismissed_at: None,
            shared: false,
            edit: false,
            automation: None,
        })
    );
    assert_eq!(review.proposals(), Vec::<u32>::new());
    assert_eq!(
        review.answer_proposal(1, Answer::Endorse, at(5), None),
        Err(Refusal::Comment(1, Why::NotProposed))
    );

    let number = review.submit(pass(6)).unwrap();

    let comment = review.comment(1).unwrap();
    assert_eq!(comment.status(), Status::Open);
    assert_eq!(review.passes.get(number).unwrap().comments, [1]);
    assert_eq!(
        comment.replies[0].pass,
        Some(number),
        "the note went with it"
    );
}

/// A dismissed proposal stays in the review, closed and kept from the
/// assistant; reopening it proposes it again.
#[test]
fn dismissing_a_proposal_keeps_it_closed() {
    let mut review = proposing();

    review
        .answer_proposal(
            1,
            Answer::Dismiss { share: false },
            at(4),
            Some(note("Out of scope.", 4)),
        )
        .unwrap();

    let comment = review.comment(1).unwrap();
    assert_eq!(comment.status(), Status::Dismissed);
    assert!(!comment.awaits_assistant());
    assert_eq!(comment.replies, [note("Out of scope.", 4)]);
    assert_eq!(review.proposals(), Vec::<u32>::new());

    assert_eq!(review.comment_mut(1).unwrap().reopen(), Ok(true));
    assert_eq!(review.comment(1).unwrap().status(), Status::Proposed);
}

/// A dismissal the reviewer shares goes with the next pass, with its note, for
/// the assistant's view.
#[test]
fn a_shared_dismissal_goes_with_the_next_pass() {
    let mut review = proposing();
    review.delegations.end(1, ended(at(3)));
    review
        .answer_proposal(
            1,
            Answer::Dismiss { share: true },
            at(4),
            Some(note("Not convinced.", 4)),
        )
        .unwrap();
    assert_eq!(review.comment(1).unwrap().status(), Status::Draft);

    let pass = review
        .submit(NewPass {
            author: JANE.to_owned(),
            created_at: at(5),
            version: 1,
            only: vec![],
            message: None,
            conversation: None,
            round: None,
        })
        .unwrap();

    let comment = review.comment(1).unwrap();
    assert_eq!(comment.status(), Status::Open);
    assert_eq!(comment.replies[0].pass, Some(pass), "the note went with it");
}

/// The delegate's text stays as written: it can't be edited or withdrawn before
/// a pass sends it, whatever the reviewer's answer.
#[test]
fn a_delegates_text_stays_as_written() {
    let mut review = proposing();
    let edit = || Edit {
        body: Some("Better.".to_owned()),
        ..Edit::default()
    };

    assert_eq!(
        review.edit(1, edit()),
        Err(Refusal::Comment(1, Why::Delegated))
    );
    assert_eq!(
        review.withdraw(1, None),
        Err(Refusal::Comment(1, Why::Delegated))
    );

    review
        .answer_proposal(1, Answer::Endorse, at(4), None)
        .unwrap();
    assert_eq!(
        review.edit(1, edit()),
        Err(Refusal::Comment(1, Why::Delegated))
    );
    assert_eq!(
        review.withdraw(1, None),
        Err(Refusal::Comment(1, Why::Delegated))
    );
}

/// A review whose reviewer comment #1 a first pass sent and the assistant
/// declined, with delegated review 1 of `rfd` running in `jp-c1`.
fn declined() -> Review {
    let mut review = review();
    review
        .add_comment(NewComment {
            role: Role::Reviewer,
            ..finding("Bind to loopback.")
        })
        .unwrap();
    review.submit(pass(1)).unwrap();
    review
        .answer(1, Reply {
            role: Role::Assistant,
            verdict: Some(Verdict::Decline),
            ..note("It already does.", 2)
        })
        .unwrap();
    review.passes.end(1, ended(at(3)));
    review.delegate(delegation("rfd")).unwrap();
    review.delegations.created(1, "jp-c1");

    review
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

/// A note goes with the answer it was written on: dismissed with a reason for
/// the delegate, reopened, and endorsed with a note of its own, the proposal
/// goes to the assistant with that note alone, and the reason stays in its
/// thread.
#[test]
fn a_note_on_an_answer_reopening_set_aside_is_not_sent() {
    let mut review = proposing();
    review.delegations.end(1, ended(at(3)));
    review
        .answer_proposal(
            1,
            Answer::Dismiss { share: false },
            at(4),
            Some(note("Out of scope.", 4)),
        )
        .unwrap();
    review.comment_mut(1).unwrap().reopen().unwrap();
    review
        .answer_proposal(1, Answer::Endorse, at(6), Some(note("Go ahead.", 6)))
        .unwrap();

    let number = review.submit(pass(7)).unwrap();

    let notes: Vec<(&str, Option<u32>)> = review
        .comment(1)
        .unwrap()
        .replies
        .iter()
        .map(|reply| (reply.body.as_str(), reply.pass))
        .collect();
    assert_eq!(notes, [
        ("Out of scope.", None),
        ("Go ahead.", Some(number))
    ]);
}

/// A review's passes never run in a conversation its delegated reviews run in,
/// which holds the delegate's instructions and reasoning.
#[test]
fn a_pass_is_refused_a_delegates_conversation() {
    let mut review = proposing();
    review.delegations.end(1, ended(at(3)));
    review
        .answer_proposal(1, Answer::Endorse, at(4), None)
        .unwrap();

    assert_eq!(
        review.submit(NewPass {
            conversation: Some("jp-c1".to_owned()),
            ..pass(5)
        }),
        Err(Refusal::Delegate("jp-c1".to_owned()))
    );
    assert_eq!(review.passes.conversation, None);
    assert_eq!(
        review.submit(NewPass {
            conversation: Some("jp-c2".to_owned()),
            ..pass(5)
        }),
        Ok(1)
    );
}

/// A delegate replies only in an open thread: a draft has nothing to reply to.
#[test]
fn a_reply_is_proposed_in_an_open_thread() {
    let mut review = declined();
    review
        .add_comment(NewComment {
            role: Role::Reviewer,
            ..finding("Unsent.")
        })
        .unwrap();

    assert_eq!(
        review.propose_reply(1, 2, finding("On a draft.")),
        Err(Refusal::Comment(2, Why::Draft))
    );
    assert_eq!(review.propose_reply(1, 1, finding("It doesn't.")), Ok(3));
    let proposed = review.comment(3).unwrap();
    assert_eq!(proposed.reply_to, Some(1));
    assert_eq!(proposed.status(), Status::Proposed);
}

/// The pass that sends an endorsed reply moves it into its thread, as the
/// delegate's reply with the reviewer's note after it, and sends the thread in
/// its place; its number then names the thread it went to.
#[test]
fn a_pass_sends_a_proposed_reply_into_its_thread() {
    let mut review = declined();
    review
        .propose_reply(1, 1, finding("The Security section says otherwise."))
        .unwrap();
    review.delegations.end(1, ended(at(4)));
    review
        .answer_proposal(2, Answer::Endorse, at(5), Some(note("Agreed.", 5)))
        .unwrap();

    let number = review.submit(pass(6)).unwrap();

    assert_eq!(review.passes.get(number).unwrap().comments, [1]);
    assert_eq!(
        review.comment(2),
        Err(Refusal::Comment(2, Why::SentInto(1)))
    );
    let thread = review.comment(1).unwrap();
    let delegate = &thread.replies[1];
    assert_eq!(
        (
            delegate.author.as_str(),
            delegate.body.as_str(),
            delegate.pass
        ),
        (
            "whoever the tool says",
            "The Security section says otherwise.",
            Some(number)
        )
    );
    assert_eq!(
        delegate.proposed.as_ref().map(|found| found.number),
        Some(2)
    );
    assert_eq!(thread.replies[2].body, "Agreed.");
    assert_eq!(thread.replies[2].pass, Some(number));
    assert_eq!(thread.status(), Status::Open);
}

/// A pass would send a proposal unread, so it waits until every proposal is
/// answered.
#[test]
fn a_pass_is_refused_while_proposals_wait() {
    let mut review = proposing();
    review.delegations.end(1, ended(at(3)));
    let pass = || NewPass {
        author: JANE.to_owned(),
        created_at: at(7),
        version: 1,
        only: vec![],
        message: Some("Go.".to_owned()),
        conversation: None,
        round: None,
    };

    assert_eq!(review.submit(pass()), Err(Refusal::Proposals(1)));

    review
        .answer_proposal(1, Answer::Endorse, at(8), None)
        .unwrap();
    assert_eq!(review.submit(pass()), Ok(1));
    assert_eq!(review.comment(1).unwrap().status(), Status::Open);
}

#[test]
fn a_proposal_takes_no_reply_and_no_resolution() {
    let mut review = proposing();

    assert_eq!(
        review.reply(1, JANE.to_owned(), at(9), "Hm.".to_owned()),
        Err(Refusal::Comment(1, Why::Proposed))
    );
    assert_eq!(
        review.resolve(1, at(9)),
        Err(Refusal::Comment(1, Why::Proposed))
    );
}

/// A pass and a delegated review hold the same `.pass` lock, and the model
/// refuses either while the other runs.
#[test]
fn a_delegated_review_and_a_pass_never_run_at_once() {
    let mut review = review();
    review.add_comment(finding("Mine.")).unwrap();
    review.comments[0].role = Role::Reviewer;
    review
        .submit(NewPass {
            author: JANE.to_owned(),
            created_at: at(1),
            version: 1,
            only: vec![],
            message: None,
            conversation: None,
            round: None,
        })
        .unwrap();

    assert_eq!(
        review.delegate(delegation("rfd")),
        Err(Refusal::PassRunning(1))
    );

    review.passes.interrupt(at(2));
    review.delegate(delegation("rfd")).unwrap();
    assert_eq!(
        review.delegate(delegation("security")),
        Err(Refusal::DelegationRunning(1))
    );
    assert_eq!(review.close(at(3)), Err(Refusal::DelegationRunning(1)));
}

/// A profile's later runs reuse its conversation; another profile gets its own.
#[test]
fn each_profile_keeps_its_conversation() {
    let mut review = review();
    review.delegate(delegation("rfd")).unwrap();
    review.delegations.created(1, "jp-c1");
    review.delegations.end(1, ended(at(2)));

    review.delegate(delegation("security")).unwrap();
    assert_eq!(review.delegations.get(2).unwrap().conversation, None);
    review.delegations.created(2, "jp-c2");
    review.delegations.end(2, ended(at(3)));

    review.delegate(delegation("rfd")).unwrap();
    assert_eq!(
        review.delegations.get(3).unwrap().conversation.as_deref(),
        Some("jp-c1")
    );
    assert_eq!(
        review.delegations.previous(3).map(|found| found.number),
        Some(1)
    );
    assert_eq!(review.delegations.previous(2), None);
}

#[test]
fn a_delegated_review_left_running_is_interrupted() {
    let mut review = review();
    review.delegate(delegation("rfd")).unwrap();

    assert_eq!(review.delegations.interrupt(at(5)), [1]);
    assert_eq!(review.delegations.interrupt(at(6)), Vec::<u32>::new());
    assert_eq!(
        review
            .delegations
            .get(1)
            .unwrap()
            .ended
            .as_ref()
            .map(|found| found.outcome),
        Some(Outcome::Interrupted)
    );
    assert_eq!(
        review.delegations.previous(1),
        None,
        "an interrupted run never read its message"
    );
}

/// `review.json` keeps delegated reviews beside passes, and a review written
/// before them reads back with none.
#[test]
fn delegations_round_trip_through_review_json() {
    let review = proposing();

    let written = serde_json::to_value(&review).unwrap();
    assert_eq!(written["delegates"], serde_json::json!({ "rfd": "jp-c1" }));
    assert_eq!(
        written["comments"][0]["proposal"],
        serde_json::json!({ "delegation": 1 })
    );
    assert_eq!(serde_json::from_value::<Review>(written).unwrap(), review);

    let mut older = serde_json::to_value(self::review()).unwrap();
    older.as_object_mut().unwrap().remove("delegations");
    assert_eq!(
        serde_json::from_value::<Review>(older).unwrap().delegations,
        Delegations::default()
    );
}
