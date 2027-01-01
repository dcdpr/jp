//! `jp review automate`, run the way the host runs it: the delegate's and the
//! assistant's tool calls are answered in sessions of their own while each turn
//! runs.

use std::time::{Duration, Instant};

use pretty_assertions::assert_eq;

use super::{
    delegate_tests::{init_with, proposing, replying},
    *,
};

/// The options an automated review needs: one profile, `rfd`, and `delay_secs`
/// to wait before each run after the first.
fn options(delay_secs: u32) -> Map<String, Value> {
    Map::from_iter([
        (
            "delegate".to_owned(),
            json!({ "profiles": { "rfd": { "label": "RFD review", "cfg": ["review/delegate"] } } }),
        ),
        ("automate".to_owned(), json!({ "delay_secs": delay_secs })),
    ])
}

/// The delegate's proposal on `First`, which is comment `#1` of a review that
/// held none.
fn proposing_on_first(root: &Utf8Path, id: &str) -> Step {
    proposing(
        root,
        json!({ "review": id, "path": "docs/a.md", "lines": "3", "quote": "First", "body": "Name it." }),
    )
}

/// Two rounds of an automated review of at most five, run from the terminal,
/// returning what the plugin sent: the delegate proposes on `First`, the
/// assistant edits the file and accepts, and the second delegated review
/// proposes nothing.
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

/// Two rounds from the terminal: the delegate proposes, the proposal goes to
/// the assistant unread with edits allowed, the assistant edits the file, and
/// the second delegated review proposes nothing.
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

/// The message of each run says it belongs to an automated review, in the
/// message itself: the round, that nobody reads in between, whether the
/// assistant may escalate, and who referred each comment.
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
             review\n\nThis delegated review is round 1 of at most 5 of automated review 1. The \
             reviewer reads nothing between rounds: your proposals go to the assistant unread, \
             and the assistant may edit the files for them.\n\n## docs/a.md (version 1)\n\n```\n1 \
             | # Title\n2 |\n3 | First line.\n4 | Second line.\n```\n"
        )
    );
    assert_eq!(
        queries[1].content,
        format!(
            "# Review {id}, pass 1\n\n## Automated review\n\nThis pass is round 1 of at most 5 of \
             automated review 1. The reviewer reads nothing between rounds: the comments a \
             delegated review proposed were referred to you unread, with edits allowed.\n\nYou \
             may reply `escalate` to a comment that is too significant to settle without the \
             reviewer. It makes no change to the files: the automated review ends when this pass \
             does, and the comment waits for the reviewer. Answer the other comments as \
             usual.\n\n## docs/a.md (version 1)\n\n```\n1 | # Title\n2 |\n3 | First line.\n4 | \
             Second line.\n```\n\n## Comments\n\n### {id}#1 at docs/a.md:3:1-3:6, by rfd's \
             delegated review, referred by automated review 1, unread by the reviewer\n\nThe \
             reviewer has not judged this finding and does not stand behind it. Judge it on its \
             merits: when it holds, edit the files for it and reply with the verdict that fits; \
             when it doesn't, decline and say why.\n\n> First\n\nName it.\n"
        )
    );
    // The delegate's message goes with the delegated review of round 1 alone.
    assert!(
        queries[2].content.starts_with(&format!(
            "# Review {id}, delegated review 2 (rfd)\n\n## Automated review\n\nThis delegated \
             review is round 2 of at most 5 of automated review 1."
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

/// `jp review show` says how each automated review went.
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

/// Ctrl-C during the wait before a pass ends the automated review at once: the
/// pass never starts, and the proposals it referred wait for the reviewer's
/// next pass.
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
         Ctrl-C stops the automated review.\nAutomated review 1 ended after 1 round: the reviewer \
         stopped it.\nNo file changed.\n"
    );

    let stored = stored(root.path(), &id);
    assert_eq!(stored.get("passes"), None);
    assert_eq!(stored["automations"][0]["ended"]["reason"], "cancelled");
    assert_eq!(stored["automations"][0].get("next"), None);
    let shown = run_json(root.path(), &["show", &id]);
    assert_eq!(shown["comments"][0]["status"], "draft");
}

/// Ctrl-C during a run stops the run's turn, and the automated review ends as
/// cancelled rather than as a run that failed.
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

/// A wait that nobody cuts short runs out, and the pass starts on its own: the
/// host sends nothing until the pass is recorded.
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
         after 1 round: it reached its limit of 1 round.\nNo file changed.\n"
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

/// The assistant escalates a comment: the pass goes on, and the automated
/// review ends when it does, naming the comment left to the reviewer.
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

/// Outside an automated review the verdict is refused, and the refusal names
/// the verdict to use instead.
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
                    "{review}#1 can't be escalated: the verdict `escalate` is for a pass an \
                     automated review started, when that automated review lets you escalate. \
                     Reply `ask` instead."
                )
            );
        })),
        completed(QueryOutcome::Finished),
    ]);

    assert_eq!(stored(root.path(), &id)["comments"][0].get("replies"), None);
}

/// A run the host can't run ends the automated review, and the command with
/// what went wrong.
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
                "Automated review 1 ended after 1 round: delegated review 1 didn't complete. the \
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

/// Under `jp -F json` the command prints the automated review as recorded, and
/// nothing while it runs.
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

/// Starting follows the rule sending a pass does: proposals that wait are the
/// reviewer's to answer first.
#[test]
fn starting_is_refused_while_proposals_wait() {
    let root = workspace();
    let id = start(root.path());
    session(vec![
        init_with(root.path(), &["delegate", &id], options(0)),
        created(),
        proposing_on_first(root.path(), &id),
        answered(QueryOutcome::Finished, None),
    ]);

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
                "1 proposal waits in {id}; endorse, refer, or dismiss them before sending a pass \
                 (`jp review endorse --all {id}`, `jp review refer --all {id}`, or `jp review \
                 dismiss --all {id}`)."
            ))
        )
    );
    assert_eq!(stored(root.path(), &id).get("automations"), None);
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
        (
            1,
            Some("The number of rounds must allow at least one round.")
        )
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

/// One process drives a review's automated review, which its lock says.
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

/// An automated review without an end whose lock nobody holds was left by a
/// process that is gone, which the next command to read the review records;
/// while a process holds the lock, it is left as it is.
#[test]
fn an_automated_review_left_by_a_gone_process_is_recorded_as_interrupted() {
    let root = workspace();
    let id = start(root.path());
    let review_id: ReviewId = id.parse().unwrap();
    let store = Store::new(root.path().join(".user/review"));
    let owner = store.lock_automation(review_id).unwrap();
    store
        .update(review_id, |review, _| {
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
            "Automated review 1 ended after 0 rounds: the process running it exited.\nNo file \
             changed.\n"
        ),
        "{left}"
    );
}
