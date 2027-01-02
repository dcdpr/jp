use chrono::TimeZone as _;
use pretty_assertions::assert_eq;

use super::*;
use crate::{
    anchor::{Anchor, Target},
    delegation::NewDelegation,
    model::{Content, Files, NewComment, Reply, Why},
    pass::NewPass,
};

const JANE: &str = "Jane Doe <jane@example.com>";

fn at(minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 1, 4, 10, minute, 0).unwrap()
}

fn step_now(review: &Review) -> Step {
    step(review, 1, at(30), Duration::zero())
}

fn automated(max_rounds: u32, escalate: bool) -> Review {
    let mut review = Review::new("Review of a.md".to_owned(), JANE.to_owned(), at(0), vec![
        "a.md".to_owned(),
    ]);
    review.record(
        Files::from([("a.md".to_owned(), Some("aaaa".to_owned()).into())]),
        None,
        at(0),
    );
    review
        .automate(NewAutomation {
            author: JANE.to_owned(),
            created_at: at(1),
            profile: "rfd".to_owned(),
            max_rounds,
            escalate,
            version: 1,
        })
        .unwrap();

    review
}

fn round_of(round: u32) -> RoundRef {
    RoundRef {
        automation: 1,
        round,
    }
}

fn ended(outcome: Outcome) -> Ended {
    Ended {
        outcome,
        at: at(20),
        version: Some(1),
        error: None,
        answer: None,
    }
}

fn delegate(review: &mut Review, started: Option<RoundRef>) -> u32 {
    let number = review
        .delegate(NewDelegation {
            profile: "rfd".to_owned(),
            author: JANE.to_owned(),
            created_at: at(2),
            version: 1,
            message: None,
            round: started,
        })
        .unwrap();
    review.delegations.created(number, "jp-c1");

    number
}

fn propose(review: &mut Review, delegation: u32) -> u32 {
    review
        .propose(delegation, NewComment {
            role: Role::Reviewer,
            author: "rfd".to_owned(),
            created_at: at(3),
            content: Content {
                anchor: Anchor {
                    version: 1,
                    target: Target::Review,
                },
                body: "This is wrong.".to_owned(),
                suggestion: None,
                question: false,
            },
        })
        .unwrap()
}

fn delegated(review: &mut Review, in_round: u32, proposals: usize) -> Vec<u32> {
    let delegation = delegate(review, Some(round_of(in_round)));
    let numbers = (0..proposals)
        .map(|_| propose(review, delegation))
        .collect();
    review
        .delegations
        .end(delegation, ended(Outcome::Completed));
    review.refer_unread(1, at(4)).unwrap();

    numbers
}

fn submit(review: &mut Review, started: Option<RoundRef>) -> u32 {
    let number = review
        .submit(NewPass {
            author: JANE.to_owned(),
            created_at: at(5),
            version: 1,
            only: vec![],
            message: None,
            conversation: None,
            round: started,
        })
        .unwrap();
    review.passes.created(number, "jp-c2");

    number
}

fn answer(review: &mut Review, number: u32, verdict: Verdict) -> Result<(), Refusal> {
    review.answer(number, Reply {
        role: Role::Assistant,
        author: "assistant".to_owned(),
        created_at: at(6),
        body: "Replied.".to_owned(),
        verdict: Some(verdict),
        pass: None,
        change: None,
        reference: None,
        proposed: None,
        suggestion: None,
    })
}

fn passed(review: &mut Review, in_round: u32, comments: &[u32], verdict: Verdict) -> u32 {
    let pass = submit(review, Some(round_of(in_round)));
    for number in comments {
        answer(review, *number, verdict).unwrap();
    }
    review.passes.end(pass, ended(Outcome::Completed));

    pass
}

fn stop(reason: Reason) -> Step {
    Step::Stop {
        reason,
        comments: vec![],
    }
}

#[test]
fn an_automated_review_starts_with_the_delegated_review_of_round_one() {
    let review = automated(10, true);

    assert_eq!(step_now(&review), Step::Delegate { round: 1 });
    // The first run starts immediately regardless of delay.
    assert_eq!(
        step(&review, 1, at(30), Duration::seconds(5)),
        Step::Delegate { round: 1 }
    );
}

#[test]
fn nothing_is_done_while_a_run_it_started_runs() {
    let mut review = automated(10, true);
    delegate(&mut review, Some(round_of(1)));

    assert_eq!(step_now(&review), Step::Nothing);

    let mut review = automated(10, true);
    delegated(&mut review, 1, 1);
    submit(&mut review, Some(round_of(1)));

    assert_eq!(step_now(&review), Step::Nothing);
}

#[test]
fn the_proposals_of_a_delegated_review_are_referred_before_its_pass() {
    let mut review = automated(10, true);
    let delegation = delegate(&mut review, Some(round_of(1)));
    propose(&mut review, delegation);
    review
        .delegations
        .end(delegation, ended(Outcome::Completed));

    assert_eq!(step_now(&review), Step::Refer);

    assert_eq!(review.refer_unread(1, at(4)), Ok(vec![1]));
    assert_eq!(step_now(&review), Step::Pass { round: 1 });
}

#[test]
fn a_proposal_it_refers_allows_edits_and_names_it() {
    let mut review = automated(10, true);
    delegated(&mut review, 1, 1);

    let proposal = review.comment(1).unwrap().proposal.clone().unwrap();

    assert_eq!(proposal.referred_at, Some(at(4)));
    assert!(proposal.edit);
    assert_eq!(proposal.automation, Some(1));
    assert_eq!(
        review.refer_unread(2, at(4)),
        Err(Refusal::Automation(AutomationRefusal::NotRunning(2)))
    );
}

#[test]
fn nothing_proposed_ends_it_when_nothing_waits_on_the_assistant() {
    let mut review = automated(10, true);
    delegated(&mut review, 1, 0);

    assert_eq!(step_now(&review), stop(Reason::NothingProposed));
}

#[test]
fn a_draft_of_the_reviewers_goes_out_when_nothing_was_proposed() {
    let mut review = automated(10, true);
    review
        .add_comment(NewComment {
            role: Role::Reviewer,
            author: JANE.to_owned(),
            created_at: at(1),
            content: Content {
                anchor: Anchor {
                    version: 1,
                    target: Target::Review,
                },
                body: "Mine.".to_owned(),
                suggestion: None,
                question: false,
            },
        })
        .unwrap();
    delegated(&mut review, 1, 0);

    assert_eq!(step_now(&review), Step::Pass { round: 1 });
}

#[test]
fn a_run_that_did_not_complete_ends_it() {
    for (outcome, reason) in [
        (Outcome::Failed, Reason::RunFailed),
        (Outcome::Stopped, Reason::RunFailed),
        (Outcome::Interrupted, Reason::Interrupted),
    ] {
        let mut review = automated(10, true);
        let delegation = delegate(&mut review, Some(round_of(1)));
        review.delegations.end(delegation, ended(outcome));
        assert_eq!(step_now(&review), stop(reason), "delegation {outcome}");

        let mut review = automated(10, true);
        delegated(&mut review, 1, 1);
        let pass = submit(&mut review, Some(round_of(1)));
        review.passes.end(pass, ended(outcome));
        assert_eq!(step_now(&review), stop(reason), "pass {outcome}");
    }
}

#[test]
fn a_pass_that_answered_everything_leads_to_the_next_round() {
    let mut review = automated(10, true);
    let proposals = delegated(&mut review, 1, 2);
    passed(&mut review, 1, &proposals, Verdict::Accept);

    assert_eq!(step_now(&review), Step::Delegate { round: 2 });
}

#[test]
fn max_rounds_ends_it_after_the_last_allowed_round() {
    let mut review = automated(1, true);
    let proposals = delegated(&mut review, 1, 1);
    passed(&mut review, 1, &proposals, Verdict::Accept);

    assert_eq!(step_now(&review), stop(Reason::MaxRounds));
}

#[test]
fn escalated_ends_it_naming_the_escalated_comments() {
    let mut review = automated(10, true);
    delegated(&mut review, 1, 3);
    let pass = submit(&mut review, Some(round_of(1)));
    answer(&mut review, 1, Verdict::Escalate).unwrap();
    answer(&mut review, 2, Verdict::Accept).unwrap();
    answer(&mut review, 3, Verdict::Escalate).unwrap();
    review.passes.end(pass, ended(Outcome::Completed));

    assert_eq!(step_now(&review), Step::Stop {
        reason: Reason::Escalated,
        comments: vec![1, 3],
    });
    // An escalated comment waits on the reviewer, as one answered `ask` does.
    assert!(!review.comment(1).unwrap().awaits_assistant());
}

#[test]
fn escalate_is_refused_where_no_automated_review_allows_it() {
    let mut forbidding = automated(10, false);
    delegated(&mut forbidding, 1, 1);
    submit(&mut forbidding, Some(round_of(1)));
    assert!(!forbidding.may_escalate());
    assert_eq!(
        answer(&mut forbidding, 1, Verdict::Escalate),
        Err(Refusal::Automation(AutomationRefusal::Escalation(1)))
    );

    // A pass the reviewer sends ends the automated review, and takes no
    // escalation.
    let mut taken_over = automated(10, true);
    delegated(&mut taken_over, 1, 1);
    submit(&mut taken_over, None);
    assert!(!taken_over.may_escalate());
    assert_eq!(
        answer(&mut taken_over, 1, Verdict::Escalate),
        Err(Refusal::Automation(AutomationRefusal::Escalation(1)))
    );

    let mut allowing = automated(10, true);
    delegated(&mut allowing, 1, 1);
    submit(&mut allowing, Some(round_of(1)));
    assert!(allowing.may_escalate());
    assert_eq!(answer(&mut allowing, 1, Verdict::Escalate), Ok(()));
}

/// `escalate` ends the automated review rather than judging the comment, so it
/// is the one verdict a reply in the assistant's own thread carries.
#[test]
fn a_reply_the_delegate_proposed_in_the_assistants_thread_can_be_escalated() {
    let mut review = automated(10, true);
    let content = |body: &str| Content {
        anchor: Anchor {
            version: 1,
            target: Target::Review,
        },
        body: body.to_owned(),
        suggestion: None,
        question: false,
    };
    review
        .add_comment(NewComment {
            role: Role::Assistant,
            author: "assistant".to_owned(),
            created_at: at(1),
            content: content("The flag is undocumented."),
        })
        .unwrap();
    let delegation = delegate(&mut review, Some(round_of(1)));
    review
        .propose_reply(delegation, 1, NewComment {
            role: Role::Reviewer,
            author: "rfd".to_owned(),
            created_at: at(3),
            content: content("Then remove the flag."),
        })
        .unwrap();
    review
        .delegations
        .end(delegation, ended(Outcome::Completed));
    review.refer_unread(1, at(4)).unwrap();
    let pass = submit(&mut review, Some(round_of(1)));

    assert_eq!(
        answer(&mut review, 1, Verdict::Decline),
        Err(Refusal::Comment(1, Why::VerdictRefused))
    );
    assert_eq!(answer(&mut review, 1, Verdict::Escalate), Ok(()));
    review.passes.end(pass, ended(Outcome::Completed));

    assert_eq!(step_now(&review), Step::Stop {
        reason: Reason::Escalated,
        comments: vec![1],
    });
}

#[test]
fn unanswered_ends_it_naming_the_comments_left_without_a_reply() {
    let mut review = automated(10, true);
    delegated(&mut review, 1, 2);
    passed(&mut review, 1, &[1], Verdict::Accept);

    assert_eq!(step_now(&review), Step::Stop {
        reason: Reason::Unanswered,
        comments: vec![2],
    });
}

#[test]
fn declined_twice_ends_it_after_two_rounds_of_nothing_but_declines() {
    let mut review = automated(10, true);
    let first = delegated(&mut review, 1, 2);
    passed(&mut review, 1, &first, Verdict::Decline);

    assert_eq!(step_now(&review), Step::Delegate { round: 2 });

    let second = delegated(&mut review, 2, 1);
    passed(&mut review, 2, &second, Verdict::Decline);

    assert_eq!(step_now(&review), stop(Reason::DeclinedTwice));
}

#[test]
fn one_verdict_other_than_decline_keeps_it_going() {
    let mut review = automated(10, true);
    let first = delegated(&mut review, 1, 1);
    passed(&mut review, 1, &first, Verdict::Decline);
    delegated(&mut review, 2, 2);
    let pass = submit(&mut review, Some(round_of(2)));
    answer(&mut review, 2, Verdict::Decline).unwrap();
    answer(&mut review, 3, Verdict::Amend).unwrap();
    review.passes.end(pass, ended(Outcome::Completed));

    assert_eq!(step_now(&review), Step::Delegate { round: 3 });
}

#[test]
fn declines_in_rounds_apart_do_not_end_it() {
    let mut review = automated(10, true);
    let first = delegated(&mut review, 1, 1);
    passed(&mut review, 1, &first, Verdict::Decline);
    let second = delegated(&mut review, 2, 1);
    passed(&mut review, 2, &second, Verdict::Accept);
    let third = delegated(&mut review, 3, 1);
    passed(&mut review, 3, &third, Verdict::Decline);

    assert_eq!(step_now(&review), Step::Delegate { round: 4 });
}

#[test]
fn a_run_after_the_first_waits_until_it_is_due() {
    let delay = Duration::seconds(5);
    let mut review = automated(10, true);
    delegated(&mut review, 1, 1);
    let next = NextRun {
        round: 1,
        kind: RunKind::Pass,
        at: at(30) + delay,
    };

    assert_eq!(step(&review, 1, at(30), delay), Step::Wait(next));

    review.schedule(1, next).unwrap();
    assert_eq!(
        step(&review, 1, at(30) + Duration::seconds(4), delay),
        Step::Wait(next)
    );
    assert_eq!(step(&review, 1, at(30) + delay, delay), Step::Pass {
        round: 1
    });

    // Starting the run clears the scheduled `next` entry.
    let pass = submit(&mut review, Some(round_of(1)));
    assert_eq!(review.automations.get(1).unwrap().next, None);
    answer(&mut review, 1, Verdict::Accept).unwrap();
    review.passes.end(pass, ended(Outcome::Completed));

    assert_eq!(
        step(&review, 1, at(40), delay),
        Step::Wait(NextRun {
            round: 2,
            kind: RunKind::Delegation,
            at: at(40) + delay,
        })
    );
}

#[test]
fn an_ended_automated_review_does_nothing_more() {
    let mut review = automated(10, true);

    assert!(review.end_automation(1, Reason::Cancelled, at(9), vec![], None));

    assert_eq!(step_now(&review), Step::Nothing);
    assert_eq!(step(&review, 7, at(30), Duration::zero()), Step::Nothing);
    assert_eq!(
        review.automations.get(1).unwrap().ended,
        Some(AutomationEnded {
            reason: Reason::Cancelled,
            at: at(9),
            version: Some(1),
            comments: vec![],
            error: None,
        })
    );
    // It ends once.
    assert!(!review.end_automation(1, Reason::MaxRounds, at(10), vec![], None));
    assert_eq!(
        review.schedule(1, NextRun {
            round: 1,
            kind: RunKind::Pass,
            at: at(11),
        }),
        Err(Refusal::Automation(AutomationRefusal::NotRunning(1)))
    );
}

#[test]
fn a_run_it_did_not_start_ends_it_as_taken_over() {
    let mut review = automated(10, true);
    delegated(&mut review, 1, 1);

    let pass = submit(&mut review, None);

    let found = review.automations.get(1).unwrap();
    assert_eq!(
        found.ended.as_ref().map(|ended| ended.reason),
        Some(Reason::TakenOver)
    );
    assert_eq!(found.runs, [AutomationRun {
        round: 1,
        kind: RunKind::Delegation,
        number: 1,
    }]);
    assert_eq!(review.automations.for_run(RunKind::Pass, pass), None);

    let mut review = automated(10, true);
    delegate(&mut review, None);
    assert_eq!(
        review
            .automations
            .get(1)
            .unwrap()
            .ended
            .as_ref()
            .map(|ended| ended.reason),
        Some(Reason::TakenOver)
    );
}

#[test]
fn a_run_of_an_automated_review_that_ended_is_refused() {
    let mut review = automated(10, true);
    delegated(&mut review, 1, 1);
    review.end_automation(1, Reason::Cancelled, at(9), vec![], None);

    let refused = review.submit(NewPass {
        author: JANE.to_owned(),
        created_at: at(10),
        version: 1,
        only: vec![],
        message: None,
        conversation: None,
        round: Some(round_of(1)),
    });

    assert_eq!(
        refused,
        Err(Refusal::Automation(AutomationRefusal::NotRunning(1)))
    );
    assert_eq!(review.passes.list, []);
    // The proposal it referred waits for the reviewer's answer again.
    assert_eq!(review.proposals(), [1]);
}

#[test]
fn the_runs_of_an_automated_review_name_their_rounds() {
    let mut review = automated(10, true);
    let first = delegated(&mut review, 1, 1);
    passed(&mut review, 1, &first, Verdict::Accept);
    delegated(&mut review, 2, 0);

    let found = review.automations.get(1).unwrap();

    assert_eq!(found.runs, [
        AutomationRun {
            round: 1,
            kind: RunKind::Delegation,
            number: 1,
        },
        AutomationRun {
            round: 1,
            kind: RunKind::Pass,
            number: 1,
        },
        AutomationRun {
            round: 2,
            kind: RunKind::Delegation,
            number: 2,
        },
    ]);
    assert_eq!(
        review
            .automations
            .for_run(RunKind::Pass, 1)
            .map(|(found, round)| (found.number, round)),
        Some((1, 1))
    );
    assert_eq!(review.next_run_number(RunKind::Pass), 2);
    assert_eq!(review.next_run_number(RunKind::Delegation), 3);
}

#[test]
fn starting_is_refused_while_something_runs_and_takes_the_proposals_that_wait() {
    let new = || NewAutomation {
        author: JANE.to_owned(),
        created_at: at(12),
        profile: "rfd".to_owned(),
        max_rounds: 3,
        escalate: true,
        version: 1,
    };

    let mut running = automated(10, true);
    assert_eq!(
        running.automate(new()),
        Err(Refusal::Automation(AutomationRefusal::Running(1)))
    );

    running.end_automation(1, Reason::Cancelled, at(9), vec![], None);
    let delegation = delegate(&mut running, None);
    assert_eq!(running.automate(new()), Err(Refusal::DelegationRunning(1)));

    propose(&mut running, delegation);
    running
        .delegations
        .end(delegation, ended(Outcome::Completed));
    // Each automated review is numbered in turn, and counts its rounds from 1.
    assert_eq!(running.automate(new()), Ok(2));
    assert_eq!(
        step(&running, 2, at(30), Duration::zero()),
        Step::Delegate { round: 1 }
    );

    // The proposal that waited is referred with those of round 1.
    let second = delegate(
        &mut running,
        Some(RoundRef {
            automation: 2,
            round: 1,
        }),
    );
    running.delegations.end(second, ended(Outcome::Completed));
    assert_eq!(step(&running, 2, at(30), Duration::zero()), Step::Refer);
    assert_eq!(running.refer_unread(2, at(4)), Ok(vec![1]));
}

#[test]
fn a_write_by_the_reviewer_ends_it_between_runs() {
    let mut review = automated(10, true);
    delegated(&mut review, 1, 2);

    review.take_over(at(9));

    assert_eq!(
        review.automations.get(1).unwrap().ended,
        Some(AutomationEnded {
            reason: Reason::TakenOver,
            at: at(9),
            version: Some(1),
            comments: vec![],
            error: None,
        })
    );
    // The proposals it referred, and no pass sent, wait for an answer again.
    assert_eq!(review.proposals(), [1, 2]);
    let proposal = review.comment(1).unwrap().proposal.clone().unwrap();
    assert_eq!(
        (proposal.referred_at, proposal.edit, proposal.automation),
        (None, false, None)
    );
}

#[test]
fn a_write_by_the_reviewer_during_a_run_ends_it_once_the_run_has_ended() {
    let mut review = automated(10, true);
    delegated(&mut review, 1, 1);
    let pass = submit(&mut review, Some(round_of(1)));

    review.take_over(at(9));

    let found = review.automations.get(1).unwrap();
    assert_eq!(
        (found.ending, found.ended.clone()),
        (Some(Reason::TakenOver), None)
    );
    assert_eq!(step_now(&review), Step::Nothing);

    answer(&mut review, 1, Verdict::Accept).unwrap();
    review.passes.end(pass, ended(Outcome::Completed));

    assert_eq!(step_now(&review), stop(Reason::TakenOver));
    assert!(review.end_automation(1, Reason::TakenOver, at(21), vec![], None));
    assert_eq!(review.automations.get(1).unwrap().ending, None);
    // A proposal a pass sent stays as the automated review referred it.
    let proposal = review.comment(1).unwrap().proposal.clone().unwrap();
    assert_eq!((proposal.edit, proposal.automation), (true, Some(1)));
}

#[test]
fn a_review_is_not_closed_while_an_automated_review_runs() {
    let mut review = automated(10, true);

    assert_eq!(
        review.close(at(9)),
        Err(Refusal::Automation(AutomationRefusal::Running(1)))
    );

    review.end_automation(1, Reason::Cancelled, at(9), vec![], None);
    assert_eq!(review.close(at(10)), Ok(true));
}

#[test]
fn interrupting_ends_every_automated_review_without_an_end() {
    let mut review = automated(10, true);
    review
        .schedule(1, NextRun {
            round: 1,
            kind: RunKind::Pass,
            at: at(11),
        })
        .unwrap();

    assert_eq!(review.interrupt_automations(at(12)), [1]);

    let found = review.automations.get(1).unwrap();
    assert_eq!(found.next, None);
    assert_eq!(
        found.ended,
        Some(AutomationEnded {
            reason: Reason::Interrupted,
            at: at(12),
            version: Some(1),
            comments: vec![],
            error: None,
        })
    );
    assert_eq!(review.interrupt_automations(at(13)), Vec::<u32>::new());
}

#[test]
fn automated_reviews_are_stored_under_automations() {
    let mut review = automated(10, true);
    delegated(&mut review, 1, 0);
    review.end_automation(1, Reason::NothingProposed, at(9), vec![], None);

    let stored = serde_json::to_value(&review).unwrap();

    assert_eq!(
        stored["automations"],
        serde_json::json!([{
            "number": 1,
            "author": JANE,
            "created_at": "2027-01-04T10:01:00Z",
            "profile": "rfd",
            "max_rounds": 10,
            "escalate": true,
            "version": 1,
            "runs": [{ "round": 1, "kind": "delegation", "number": 1 }],
            "ended": {
                "reason": "nothing_proposed",
                "at": "2027-01-04T10:09:00Z",
                "version": 1
            }
        }])
    );
    assert_eq!(serde_json::from_value::<Review>(stored).unwrap(), review);

    // A review written before automated reviews existed reads without any.
    let plain = Review::new("Plain".to_owned(), JANE.to_owned(), at(0), vec![]);
    let stored = serde_json::to_value(&plain).unwrap();
    assert_eq!(stored.get("automations"), None);
    assert_eq!(serde_json::from_value::<Review>(stored).unwrap(), plain);
}
