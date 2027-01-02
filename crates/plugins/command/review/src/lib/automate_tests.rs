//! End-to-end tests for `jp review automate`, driving the plugin protocol while
//! executing delegate and assistant tool calls in separate sessions.

use std::time::{Duration, Instant};

use pretty_assertions::assert_eq;

use super::{
    delegate_tests::{init_with, proposing, replying},
    *,
};

fn options(delay_secs: u32) -> Map<String, Value> {
    Map::from_iter([
        (
            "delegate".to_owned(),
            json!({ "profiles": { "rfd": { "label": "RFD review", "cfg": ["review/delegate"] } } }),
        ),
        ("automate".to_owned(), json!({ "delay_secs": delay_secs })),
    ])
}

fn proposing_on_first(root: &Utf8Path, id: &str) -> Step {
    proposing(
        root,
        json!({ "review": id, "path": "docs/a.md", "lines": "3", "quote": "First", "body": "Name it." }),
    )
}

/// Run a two-round automated review: round 1 proposes on `First` and the
/// assistant accepts and edits the file; round 2 proposes nothing.
fn two_rounds(root: &Utf8Path, id: &str) -> Vec<PluginToHost> {
    let (path, review) = (root.to_owned(), id.to_owned());

    session(vec![
        init_with(
            root,
            &[
                "automate",
                id,
                "--max-rounds",
                "5",
                "-m",
                "Look at the lines.",
            ],
            options(0),
        ),
        created(),
        proposing_on_first(root, id),
        answered(QueryOutcome::Finished, Some("One finding.")),
        created(),
        Step::Act(Box::new(move || {
            fs::write(
                path.join("docs/a.md"),
                "# Title\n\nThe first line.\nSecond line.\n",
            )
            .unwrap();
            let ran = ran(&tool_call(
                &path,
                "reply",
                json!({ "comment": format!("{review}#1"), "verdict": "accept", "body": "Fixed." }),
            ));
            assert_eq!(ran.code, 0, "{:?}", ran.reason);
        })),
        completed(QueryOutcome::Finished),
        answered(QueryOutcome::Finished, Some("Nothing left.")),
    ])
}

#[test]
fn an_automated_review_runs_rounds_until_nothing_is_proposed() {
    let root = workspace();
    let id = start(root.path());

    let messages = two_rounds(root.path(), &id);

    let ran = ran(&messages);
    assert_eq!((ran.code, ran.reason), (0, None));
    assert_eq!(
        ran.text,
        format!(
            "Automated review 1: up to 5 rounds, the assistant may escalate.\nRound 1: delegated \
             review 1.\n#1  proposed  docs/a.md:3:1-3:6: Name it.\nRound 1: pass 1.\n#1  accept    \
             Fixed.\nRound 2: delegated review 2.\nAutomated review 1 ended after 2 rounds: \
             delegated review 2 proposed nothing.\nVersions 1 to 2: `jp review diff {id} --from 1 \
             --to 2`.\n"
        )
    );

    let stored = stored(root.path(), &id);
    let automation = &stored["automations"][0];
    assert_eq!(
        automation["runs"],
        json!([
            { "round": 1, "kind": "delegation", "number": 1 },
            { "round": 1, "kind": "pass", "number": 1 },
            { "round": 2, "kind": "delegation", "number": 2 }
        ])
    );
    assert_eq!(automation["ended"]["reason"], "nothing_proposed");
    assert_eq!(automation["ended"]["version"], 2);
    assert_eq!(automation.get("next"), None);
    assert_eq!(stored["comments"][0]["proposal"]["edit"], true);
    assert_eq!(stored["comments"][0]["proposal"]["automation"], 1);
}

#[test]
fn the_runs_of_an_automated_review_are_told_so_in_their_messages() {
    let root = workspace();
    let id = start(root.path());

    let messages = two_rounds(root.path(), &id);

    let queries: Vec<&QueryRequest> = messages
        .iter()
        .filter_map(|message| match message {
            PluginToHost::Query(query) => Some(query),
            _ => None,
        })
        .collect();
    assert_eq!(queries.len(), 3);
    assert_eq!(
        queries[0].content,
        format!(
            "# Review {id}, delegated review 1 (rfd)\n\nLook at the lines.\n\n## Automated \
             review\n\nThis delegated review is round 1 of at most 5 in automated review 1. The \
             reviewer does not read between rounds: your proposals go to the assistant unread, \
             and the assistant may edit files to address them.\n\n## docs/a.md (version \
             1)\n\n```\n1 | # Title\n2 |\n3 | First line.\n4 | Second line.\n```\n"
        )
    );
    assert_eq!(
        queries[1].content,
        format!(
            "# Review {id}, pass 1\n\n## Automated review\n\nThis pass is round 1 of at most 5 in \
             automated review 1. The reviewer does not read between rounds: the comments proposed \
             by the delegated review were referred to you unread, with edits allowed.\n\nYou may \
             reply `escalate` to a comment that is too significant to settle without the \
             reviewer. Do not edit files for an escalated comment: the automated review ends when \
             this pass finishes, and the comment waits for the reviewer. Answer all other \
             comments as usual.\n\n## docs/a.md (version 1)\n\n```\n1 | # Title\n2 |\n3 | First \
             line.\n4 | Second line.\n```\n\n## Comments\n\n### {id}#1 at docs/a.md:3:1-3:6, by \
             rfd's delegated review, referred by automated review 1, unanswered by the \
             reviewer\n\nThe reviewer has not judged this finding and does not stand behind it. \
             Judge it on its merits: when it holds, edit the files for it and reply with the \
             appropriate verdict; otherwise, decline and explain why.\n\n> First\n\nName it.\n"
        )
    );
    // The delegate's message goes with the delegated review of round 1 alone.
    assert!(
        queries[2].content.starts_with(&format!(
            "# Review {id}, delegated review 2 (rfd)\n\n## Automated review\n\nThis delegated \
             review is round 2 of at most 5 in automated review 1."
        )),
        "{}",
        queries[2].content
    );
    assert!(
        queries[2]
            .content
            .contains("\n\nThree rounds remain after this one.\n"),
        "{}",
        queries[2].content
    );
}

#[test]
fn show_says_how_an_automated_review_went() {
    let root = workspace();
    let id = start(root.path());
    session(vec![
        init_with(root.path(), &["automate", &id, "--no-escalate"], options(0)),
        created(),
        answered(QueryOutcome::Finished, None),
    ]);

    let shown = run_args(root.path(), &["show", &id]).text;

    assert_eq!(
        shown,
        format!(
            "# {id}: docs/a.md\n\n- **Status**: open\n- **Author**: Jane Doe \
             <jane@example.com>\n- **Files**: docs/a.md\n- **Versions**: 1\n- **Showing**: \
             version 1\n- **Delegated reviews**: 1 rfd completed\n- **Automated reviews**: 1 \
             nothing_proposed\n\n## Automated review 1\n\nAutomated review 1: up to 10 rounds, \
             the assistant may not escalate.\nRound 1: delegated review 1.\nAutomated review 1 \
             ended after 1 round: delegated review 1 proposed nothing.\nNo file changed.\n"
        )
    );
}

#[test]
fn stopping_during_a_wait_ends_it_before_the_pass_starts() {
    let root = workspace();
    let id = start(root.path());

    let messages = session(vec![
        init_with(root.path(), &["automate", &id], options(60)),
        created(),
        proposing_on_first(root.path(), &id),
        answered(QueryOutcome::Finished, None),
        Step::Send(HostToPlugin::Shutdown),
    ]);

    let ran = ran(&messages);
    assert_eq!((ran.code, ran.reason), (0, None));
    assert_eq!(
        ran.text,
        "Automated review 1: up to 10 rounds, the assistant may escalate.\nRound 1: delegated \
         review 1.\n#1  proposed  docs/a.md:3:1-3:6: Name it.\nRound 1: pass 1 starts in 60s. \
         Ctrl-C stops the automated review.\nAutomated review 1 ended after 1 round: stopped by \
         the reviewer.\nNo file changed.\n"
    );

    let stored = stored(root.path(), &id);
    assert_eq!(stored.get("passes"), None);
    assert_eq!(stored["automations"][0]["ended"]["reason"], "cancelled");
    assert_eq!(stored["automations"][0].get("next"), None);
    // The proposal it referred waits for the reviewer's answer again, which
    // holds a pass back as any proposal does.
    let shown = run_json(root.path(), &["show", &id]);
    assert_eq!(shown["comments"][0]["status"], "proposed");
    assert_eq!(shown["comments"][0]["proposal"].get("edit"), None);
    let refused = run_args(root.path(), &["submit", &id, "-m", "Go."]);
    assert_eq!(
        (refused.code, refused.reason),
        (
            1,
            Some(format!(
                "1 proposal waits in {id}; endorse, refer, or dismiss them before sending a pass \
                 (`jp review endorse --all {id}`, `jp review refer --all {id}`, or `jp review \
                 dismiss --all {id}`)."
            ))
        )
    );
}

#[test]
fn stopping_during_a_run_stops_its_turn_and_ends_it_as_cancelled() {
    let root = workspace();
    let id = start(root.path());

    let messages = session(vec![
        init_with(root.path(), &["automate", &id], options(0)),
        created(),
        Step::Send(HostToPlugin::Shutdown),
        answered(QueryOutcome::Stopped, None),
    ]);

    let ran = ran(&messages);
    assert_eq!((ran.code, ran.reason), (0, None));
    let interrupts: Vec<_> = messages
        .iter()
        .filter_map(|message| match message {
            PluginToHost::Interrupt(interrupt) => Some(interrupt.conversation.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(interrupts, [CONVERSATION]);
    let stored = stored(root.path(), &id);
    assert_eq!(stored["delegations"][0]["ended"]["outcome"], "stopped");
    assert_eq!(stored["automations"][0]["ended"]["reason"], "cancelled");
}

#[test]
fn a_wait_that_runs_out_starts_the_next_run() {
    let root = workspace();
    let id = start(root.path());
    let (path, review) = (root.path().to_owned(), id.clone());

    let messages = session(vec![
        init_with(
            root.path(),
            &["automate", &id, "--max-rounds", "1"],
            options(1),
        ),
        created(),
        proposing_on_first(root.path(), &id),
        answered(QueryOutcome::Finished, None),
        // The host's next message is read while the command waits; holding it
        // back until the pass is recorded leaves the wait to run out.
        Step::Act(Box::new(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            while stored(&path, &review).get("passes").is_none() {
                assert!(Instant::now() < deadline, "the pass never started");
                thread::sleep(Duration::from_millis(10));
            }
        })),
        created(),
        replying(
            root.path(),
            json!({ "comment": format!("{id}#1"), "verdict": "decline", "body": "It is named." }),
        ),
        completed(QueryOutcome::Finished),
    ]);

    let ran = ran(&messages);
    assert_eq!((ran.code, ran.reason), (0, None));
    assert_eq!(
        ran.text,
        "Automated review 1: up to 1 round, the assistant may escalate.\nRound 1: delegated \
         review 1.\n#1  proposed  docs/a.md:3:1-3:6: Name it.\nRound 1: pass 1 starts in 1s. \
         Ctrl-C stops the automated review.\n#1  decline   It is named.\nAutomated review 1 ended \
         after 1 round: reached the limit of 1 round.\nNo file changed.\n"
    );
    // The last round says so.
    let pass = messages
        .iter()
        .filter_map(|message| match message {
            PluginToHost::Query(query) => Some(query.content.as_str()),
            _ => None,
        })
        .nth(1)
        .unwrap();
    assert!(pass.contains("\n\nThis is the last round.\n"), "{pass}");
}

#[test]
fn an_escalated_comment_ends_the_automated_review() {
    let root = workspace();
    let id = start(root.path());
    let (path, review) = (root.path().to_owned(), id.clone());

    let messages = session(vec![
        init_with(root.path(), &["automate", &id], options(0)),
        created(),
        proposing_on_first(root.path(), &id),
        answered(QueryOutcome::Finished, None),
        created(),
        Step::Act(Box::new(move || {
            let answered = tool_call(
                &path,
                "reply",
                json!({
                    "comment": format!("{review}#1"),
                    "verdict": "escalate",
                    "body": "Renaming it changes the API."
                }),
            );
            assert!(
                matches!(answered.get(1), Some(PluginToHost::ToolOutcome(outcome))
                    if outcome.outcome["type"] == "success"),
                "{answered:?}"
            );
        })),
        completed(QueryOutcome::Finished),
    ]);

    let ran = ran(&messages);
    assert_eq!((ran.code, ran.reason), (0, None));
    assert_eq!(
        ran.text,
        "Automated review 1: up to 10 rounds, the assistant may escalate.\nRound 1: delegated \
         review 1.\n#1  proposed  docs/a.md:3:1-3:6: Name it.\nRound 1: pass 1.\n#1  escalate  \
         Renaming it changes the API.\nAutomated review 1 ended after 1 round: the assistant \
         escalated #1 to the reviewer.\nNo file changed.\n"
    );
    let stored = stored(root.path(), &id);
    assert_eq!(
        stored["automations"][0]["ended"]["reason"],
        json!("escalated")
    );
    assert_eq!(stored["automations"][0]["ended"]["comments"], json!([1]));
}

#[test]
fn escalate_is_refused_in_a_pass_the_reviewer_sent() {
    let root = workspace();
    let id = commented(root.path());
    let (path, review) = (root.path().to_owned(), id.clone());

    session(vec![
        init_step(root.path(), &["submit", &id]),
        created(),
        Step::Act(Box::new(move || {
            let answered = tool_call(
                &path,
                "reply",
                json!({ "comment": format!("{review}#1"), "verdict": "escalate", "body": "Too big." }),
            );
            let Some(PluginToHost::ToolOutcome(outcome)) = answered.get(1) else {
                panic!("expected an outcome, got {answered:?}");
            };
            assert_eq!(outcome.outcome["type"], "error");
            assert_eq!(
                outcome.outcome["message"],
                format!(
                    "{review}#1 cannot be escalated: the verdict `escalate` is only allowed in an \
                     automated review pass with escalation enabled. Reply `ask` instead."
                )
            );
        })),
        completed(QueryOutcome::Finished),
    ]);

    assert_eq!(stored(root.path(), &id)["comments"][0].get("replies"), None);
}

#[test]
fn a_run_that_fails_ends_the_command_with_its_error() {
    let root = workspace();
    let id = start(root.path());

    let messages = session(vec![
        init_with(root.path(), &["automate", &id], options(0)),
        Step::Send(HostToPlugin::Error(ErrorResponse {
            id: Some("delegation".to_owned()),
            request: Some("query".to_owned()),
            message: "the provider is down".to_owned(),
        })),
    ]);

    let ran = ran(&messages);
    assert_eq!(
        (ran.code, ran.reason.as_deref()),
        (
            1,
            Some(
                "Automated review 1 ended after 1 round: delegated review 1 did not complete. the \
                 provider is down"
            )
        )
    );
    assert_eq!(
        ran.text,
        "Automated review 1: up to 10 rounds, the assistant may escalate.\nRound 1: delegated \
         review 1.\n"
    );
    assert_eq!(
        stored(root.path(), &id)["automations"][0]["ended"]["reason"],
        "run_failed"
    );
}

#[test]
fn an_automated_review_is_printed_as_json() {
    let root = workspace();
    let id = start(root.path());
    let init = init_message(
        root.path(),
        &["automate", &id],
        OutputFormat::Json,
        options(0),
    );

    let messages = session(vec![
        Step::Send(HostToPlugin::Init(Box::new(init))),
        created(),
        answered(QueryOutcome::Finished, None),
    ]);

    let ran = ran(&messages);
    assert_eq!((ran.code, ran.reason), (0, None));
    let printed: Value = serde_json::from_str(&ran.text).unwrap();
    assert_eq!(printed["review"], id);
    assert_eq!(printed["number"], 1);
    assert_eq!(printed["profile"], "rfd");
    assert_eq!(printed["max_rounds"], 10);
    assert_eq!(
        printed["runs"],
        json!([{ "round": 1, "kind": "delegation", "number": 1 }])
    );
    assert_eq!(printed["ended"]["reason"], "nothing_proposed");
}

#[test]
fn the_proposals_that_wait_go_along_with_an_automated_review() {
    let root = workspace();
    let id = start(root.path());
    session(vec![
        init_with(root.path(), &["delegate", &id], options(0)),
        created(),
        proposing_on_first(root.path(), &id),
        answered(QueryOutcome::Finished, None),
    ]);

    let messages = session(vec![
        init_with(
            root.path(),
            &["automate", &id, "--max-rounds", "1"],
            options(0),
        ),
        answered(QueryOutcome::Finished, None),
        created(),
        replying(
            root.path(),
            json!({ "comment": format!("{id}#1"), "verdict": "decline", "body": "It is named." }),
        ),
        completed(QueryOutcome::Finished),
    ]);

    let ran = ran(&messages);
    assert_eq!((ran.code, ran.reason), (0, None));
    assert_eq!(
        ran.text,
        "Automated review 1: up to 1 round, the assistant may escalate.\nRound 1: delegated \
         review 2.\nRound 1: pass 1.\n#1  decline   It is named.\nAutomated review 1 ended after \
         1 round: reached the limit of 1 round.\nNo file changed.\n"
    );
    let proposal = &stored(root.path(), &id)["comments"][0]["proposal"];
    assert_eq!(proposal["delegation"], 1);
    assert_eq!(proposal["edit"], true);
    assert_eq!(proposal["automation"], 1);
}

#[test]
fn an_automated_review_needs_a_round_and_a_profile() {
    let root = workspace();
    let id = start(root.path());

    let no_rounds = run_init(init_message(
        root.path(),
        &["automate", &id, "--max-rounds", "0"],
        OutputFormat::Text,
        options(0),
    ));
    let no_profile = run_args(root.path(), &["automate", &id]);

    assert_eq!(
        (no_rounds.code, no_rounds.reason.as_deref()),
        (1, Some("Maximum rounds must be at least 1."))
    );
    assert_eq!(no_profile.code, 1);
    assert!(
        no_profile
            .reason
            .as_deref()
            .is_some_and(|reason| reason.starts_with("No delegated review profile is configured")),
        "{:?}",
        no_profile.reason
    );
    assert_eq!(stored(root.path(), &id).get("automations"), None);
}

#[test]
fn a_review_is_driven_by_one_process_at_a_time() {
    let root = workspace();
    let id = start(root.path());
    let store = Store::new(root.path().join(".user/review"));
    let owner = store.lock_automation(id.parse().unwrap()).unwrap();
    assert!(owner.is_some());

    let refused = run_init(init_message(
        root.path(),
        &["automate", &id],
        OutputFormat::Text,
        options(0),
    ));

    assert_eq!(
        (refused.code, refused.reason),
        (
            1,
            Some(format!(
                "An automated review of {id} is running; stop it where it runs."
            ))
        )
    );
}

#[test]
fn an_automated_review_left_by_a_gone_process_is_recorded_as_interrupted() {
    let root = workspace();
    let id = start(root.path());
    let review_id: ReviewId = id.parse().unwrap();
    let store = Store::new(root.path().join(".user/review"));
    let owner = store.lock_automation(review_id).unwrap();
    store
        .update(review_id, Actor::Run, |review, _| {
            review
                .automate(automation::NewAutomation {
                    author: "Jane Doe <jane@example.com>".to_owned(),
                    created_at: now(),
                    profile: "rfd".to_owned(),
                    max_rounds: 3,
                    escalate: true,
                    version: 1,
                })
                .map_err(|refusal| refusal.message(review_id))
        })
        .unwrap();

    let driven = run_args(root.path(), &["show", &id]).text;
    assert!(
        driven.contains("- **Automated reviews**: 1 running\n"),
        "{driven}"
    );

    drop(owner);
    let left = run_args(root.path(), &["show", &id]).text;

    assert!(
        left.contains("- **Automated reviews**: 1 interrupted\n"),
        "{left}"
    );
    assert!(
        left.contains(
            "Automated review 1 ended after 0 rounds: the driving process exited.\nNo file \
             changed.\n"
        ),
        "{left}"
    );
}
