use pretty_assertions::assert_eq;

use super::*;

fn at(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text).unwrap().to_utc()
}

fn run(round: u32, kind: RunKind, number: u32) -> AutomationRun {
    AutomationRun {
        round,
        kind,
        number,
    }
}

fn automation() -> Automation {
    Automation {
        number: 1,
        author: "Jane Doe <jane@example.com>".to_owned(),
        created_at: at("2027-01-04T10:00:00Z"),
        profile: "rfd".to_owned(),
        max_rounds: 10,
        escalate: true,
        version: 4,
        runs: vec![run(1, RunKind::Delegation, 2), run(1, RunKind::Pass, 3)],
        next: None,
        ending: None,
        ended: None,
    }
}

fn ended(reason: Reason) -> AutomationEnded {
    AutomationEnded {
        reason,
        at: at("2027-01-04T10:09:00Z"),
        version: Some(6),
        comments: vec![],
        error: None,
    }
}

#[test]
fn an_automation_waiting_names_its_next_run() {
    let waiting = Automation {
        next: Some(NextRun {
            round: 2,
            kind: RunKind::Delegation,
            at: at("2027-01-04T10:06:05Z"),
        }),
        ..automation()
    };
    let json = concat!(
        r#"{"number":1,"author":"Jane Doe <jane@example.com>","#,
        r#""created_at":"2027-01-04T10:00:00Z","profile":"rfd","max_rounds":10,"#,
        r#""escalate":true,"version":4,"#,
        r#""runs":[{"round":1,"kind":"delegation","number":2},"#,
        r#"{"round":1,"kind":"pass","number":3}],"#,
        r#""next":{"round":2,"kind":"delegation","at":"2027-01-04T10:06:05Z"}}"#,
    );

    assert_eq!(serde_json::to_string(&waiting).unwrap(), json);
    assert_eq!(serde_json::from_str::<Automation>(json).unwrap(), waiting);
    assert_eq!(waiting.summary(), None);
    assert_eq!(waiting.span(), None);
}

#[test]
fn an_ended_automation_says_why_and_with_which_version() {
    let done = Automation {
        runs: vec![
            run(1, RunKind::Delegation, 2),
            run(1, RunKind::Pass, 3),
            run(2, RunKind::Delegation, 3),
        ],
        ended: Some(ended(Reason::NothingProposed)),
        ..automation()
    };

    assert_eq!(
        serde_json::to_value(&done).unwrap()["ended"],
        serde_json::json!({
            "reason": "nothing_proposed",
            "at": "2027-01-04T10:09:00Z",
            "version": 6
        })
    );
    assert_eq!(
        done.summary().as_deref(),
        Some("Automated review 1 ended after 2 rounds: delegated review 3 proposed nothing.")
    );
    assert_eq!(done.span(), Some([4, 6]));
}

#[test]
fn an_escalated_automation_lists_the_escalated_comments() {
    let escalated = Automation {
        ended: Some(AutomationEnded {
            comments: vec![4, 7],
            ..ended(Reason::Escalated)
        }),
        ..automation()
    };

    assert_eq!(
        serde_json::to_value(&escalated).unwrap()["ended"]["comments"],
        serde_json::json!([4, 7])
    );
    assert_eq!(
        escalated.summary().as_deref(),
        Some(
            "Automated review 1 ended after 1 round: the assistant escalated #4 and #7 to the \
             reviewer."
        )
    );
}

#[test]
fn each_reason_reads_as_the_end_of_a_sentence() {
    let why = |reason: Reason, comments: Vec<u32>, error: Option<&str>| {
        Automation {
            ended: Some(AutomationEnded {
                comments,
                error: error.map(ToOwned::to_owned),
                ..ended(reason)
            }),
            ..automation()
        }
        .end_reason_phrase()
        .unwrap()
    };

    assert_eq!(
        why(Reason::NothingProposed, vec![], None),
        "delegated review 2 proposed nothing"
    );
    assert_eq!(
        why(Reason::DeclinedTwice, vec![], None),
        "the assistant declined every comment two rounds in a row"
    );
    assert_eq!(
        why(Reason::MaxRounds, vec![], None),
        "reached the limit of 10 rounds"
    );
    assert_eq!(
        why(Reason::Escalated, vec![4, 5, 6], None),
        "the assistant escalated #4, #5, and #6 to the reviewer"
    );
    assert_eq!(
        why(Reason::Cancelled, vec![], None),
        "stopped by the reviewer"
    );
    assert_eq!(
        why(Reason::TakenOver, vec![], None),
        "the reviewer took over"
    );
    assert_eq!(
        why(Reason::RunFailed, vec![], None),
        "pass 3 did not complete"
    );
    assert_eq!(
        why(Reason::RunFailed, vec![], Some("R-1h4k2m9 is closed.")),
        "failed to start a run: R-1h4k2m9 is closed."
    );
    assert_eq!(
        why(Reason::Unanswered, vec![4], None),
        "pass 3 left #4 without a reply"
    );
    assert_eq!(
        why(Reason::Interrupted, vec![], None),
        "the driving process exited"
    );
    assert_eq!(
        why(
            Reason::Interrupted,
            vec![],
            Some("the host closed the connection")
        ),
        "interrupted: the host closed the connection"
    );
}

#[test]
fn an_automation_that_ran_one_round_of_one_says_so() {
    let done = Automation {
        max_rounds: 1,
        ended: Some(ended(Reason::MaxRounds)),
        ..automation()
    };

    assert_eq!(
        done.summary().as_deref(),
        Some("Automated review 1 ended after 1 round: reached the limit of 1 round.")
    );
}

#[test]
fn an_automation_that_started_no_run_counts_no_rounds() {
    let unstarted = Automation {
        runs: vec![],
        ended: Some(AutomationEnded {
            version: None,
            error: Some("no profile".to_owned()),
            ..ended(Reason::RunFailed)
        }),
        ..automation()
    };

    assert_eq!(unstarted.rounds(), 0);
    assert_eq!(unstarted.span(), None);
    assert_eq!(
        unstarted.summary().as_deref(),
        Some("Automated review 1 ended after 0 rounds: failed to start a run: no profile.")
    );
}

#[test]
fn reasons_are_written_in_snake_case() {
    assert_eq!(
        serde_json::to_string(&Reason::DeclinedTwice).unwrap(),
        r#""declined_twice""#
    );
    assert_eq!(
        serde_json::to_string(&Reason::TakenOver).unwrap(),
        r#""taken_over""#
    );
    assert_eq!(Reason::RunFailed.to_string(), "run_failed");
    assert_eq!(Reason::TakenOver.to_string(), "taken_over");
}
