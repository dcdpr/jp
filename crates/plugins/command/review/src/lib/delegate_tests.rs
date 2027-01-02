//! `jp review delegate`, `endorse`, `refer`, and `dismiss`, run the way the
//! host runs them, with the delegate's `review_propose` calls answered in
//! sessions of their own while the turn runs.

use pretty_assertions::assert_eq;

use super::*;

/// The options a delegated review needs: one profile, `rfd`.
fn profiled() -> Map<String, Value> {
    Map::from_iter([(
        "delegate".to_owned(),
        json!({ "profiles": { "rfd": { "label": "RFD review", "cfg": ["review/delegate"] } } }),
    )])
}

pub(super) fn init_with(root: &Utf8Path, args: &[&str], options: Map<String, Value>) -> Step {
    Step::Send(HostToPlugin::Init(Box::new(init_message(
        root,
        args,
        OutputFormat::Text,
        options,
    ))))
}

/// A `review_propose` call from [`CONVERSATION`], made while the turn runs.
pub(super) fn proposing(root: &Utf8Path, arguments: Value) -> Step {
    let root = root.to_path_buf();

    Step::Act(Box::new(move || {
        let ran = ran(&tool_call(&root, "propose", arguments));
        assert_eq!(ran.code, 0, "{:?}", ran.reason);
    }))
}

/// Run a delegated review of the review `id` under `rfd`, in which the delegate
/// proposes on `First` and on the review as a whole.
fn delegated(root: &Utf8Path, id: &str) -> (Vec<PluginToHost>, Ran) {
    let messages = session(vec![
        init_with(
            root,
            &["delegate", id, "-m", "Look at the lines."],
            profiled(),
        ),
        created(),
        proposing(
            root,
            json!({ "review": id, "path": "docs/a.md", "lines": "3", "quote": "First", "body": "Name it." }),
        ),
        proposing(root, json!({ "review": id, "body": "Too short." })),
        answered(QueryOutcome::Finished, Some("Two findings.")),
    ]);
    let ran = ran(&messages);

    (messages, ran)
}

/// The delegate reads the files and proposes on them; the proposals print as
/// they are stored, and wait for the reviewer.
#[test]
fn a_delegated_review_proposes_comments_for_the_reviewer() {
    let root = workspace();
    let id = start(root.path());

    let (messages, ran) = delegated(root.path(), &id);

    assert_eq!((ran.code, ran.reason), (0, None));
    assert_eq!(
        ran.text,
        format!(
            "Delegated review 1 on a new conversation, {CONVERSATION}.\n#1  proposed  \
             docs/a.md:3:1-3:6: Name it.\n#2  proposed  the review: Too short.\nDelegated review \
             1 completed: 2 proposals.\nEndorse, refer, or dismiss them before the next pass: `jp \
             review endorse --all {id}`, `jp review refer --all {id}`, or `jp review dismiss \
             --all {id}`.\n"
        )
    );

    let query = query_of(&messages);
    assert!(query.new);
    assert_eq!(
        query.title.as_deref(),
        Some(format!("Review {id}: docs/a.md (rfd)").as_str())
    );
    assert_eq!(query.cfg, [
        "plugins.command.review.options.assistant:=\"assistant\"",
        "plugins.command.review.options.max_chars:=600",
        "plugins.command.review.options.delegate.max_chars:=2000",
        "review/delegate",
    ]);
    assert_eq!(
        query.content,
        format!(
            "# Review {id}, delegated review 1 (rfd)\n\nLook at the lines.\n\n## docs/a.md \
             (version 1)\n\n```\n1 | # Title\n2 |\n3 | First line.\n4 | Second line.\n```\n"
        )
    );

    let review = stored(root.path(), &id);
    assert_eq!(review["delegates"], json!({ "rfd": CONVERSATION }));
    assert_eq!(review["delegations"][0]["ended"]["outcome"], "completed");
    // The tool call carries no profiles, so the delegate is named by its
    // profile's name rather than its label.
    assert_eq!(review["comments"][0]["author"], "rfd");
    assert_eq!(review["comments"][0]["role"], "reviewer");
    assert_eq!(
        review["comments"][0]["proposal"],
        json!({ "delegation": 1 })
    );
}

/// A pass would send what the reviewer hasn't read, so it waits until every
/// proposal is answered; a dismissed one stays in the review.
#[test]
fn a_pass_waits_until_every_proposal_is_answered() {
    let root = workspace();
    let id = start(root.path());
    delegated(root.path(), &id);

    let refused = run_args(root.path(), &["submit", &id, "-m", "Go."]);
    assert_eq!(
        (refused.code, refused.reason),
        (
            1,
            Some(format!(
                "2 proposals wait in {id}; endorse, refer, or dismiss them before sending a pass \
                 (`jp review endorse --all {id}`, `jp review refer --all {id}`, or `jp review \
                 dismiss --all {id}`)."
            ))
        )
    );

    let endorsed = run_args(root.path(), &[
        "endorse",
        &format!("{id}#1"),
        "-m",
        "And say why.",
    ]);
    assert_eq!(
        (endorsed.code, endorsed.text),
        (0, format!("Endorsed {id}#1.\n"))
    );
    let dismissed = run_args(root.path(), &["dismiss", "--all", &id]);
    assert_eq!(
        (dismissed.code, dismissed.text),
        (0, format!("Dismissed {id}#2.\n"))
    );

    let shown = run_json(root.path(), &["show", &id]);
    assert_eq!(shown["comments"][0]["status"], "draft");
    assert_eq!(shown["comments"][0]["replies"][0]["body"], "And say why.");
    assert_eq!(shown["comments"][1]["status"], "dismissed");
}

/// Answering several is all or nothing, so one that is no proposal answers
/// none.
#[test]
fn endorsing_a_comment_that_is_no_proposal_endorses_none() {
    let root = workspace();
    let id = commented(root.path());
    delegated(root.path(), &id);

    let refused = run_args(root.path(), &[
        "endorse",
        &format!("{id}#2"),
        &format!("{id}#1"),
    ]);

    assert_eq!(
        (refused.code, refused.reason),
        (1, Some(format!("{id}#1 is not a pending proposal.")))
    );
    assert_eq!(
        run_json(root.path(), &["show", &id])["comments"][1]["status"],
        "proposed"
    );
}

/// The delegate's later run reuses its conversation, hears how the reviewer
/// answered its earlier proposals, and reads their notes in the threads.
#[test]
fn a_later_run_hears_what_the_reviewer_did_with_its_proposals() {
    let root = workspace();
    let id = start(root.path());
    delegated(root.path(), &id);
    run_args(root.path(), &[
        "endorse",
        &format!("{id}#1"),
        "-m",
        "And say why.",
    ]);
    run_args(root.path(), &[
        "dismiss",
        &format!("{id}#2"),
        "-m",
        "It's long on purpose.",
    ]);

    let messages = session(vec![
        init_with(root.path(), &["delegate", &id], profiled()),
        answered(QueryOutcome::Finished, None),
    ]);

    let query = query_of(&messages);
    assert!(!query.new);
    assert_eq!(query.conversation, CONVERSATION);
    assert_eq!(
        query.content,
        format!(
            "# Review {id}, delegated review 2 (rfd)\n\n## Your earlier proposals\n\nThe reviewer \
             answered your earlier proposals; their notes are in the threads below. Don't \
             re-propose a dismissed finding unless the text changed in a way that makes it \
             valid.\n\n- {id}#1: endorsed by the reviewer, for the next pass\n- {id}#2: dismissed \
             by the reviewer\n\n## Comments\n\nExisting comments in the review, including your \
             earlier proposals. Don't duplicate an existing comment.\n\n### {id}#1 at \
             docs/a.md:3:1-3:6, draft, by rfd's delegated review, endorsed by the reviewer\n\n> \
             First\n\nName it.\n\n#### Reply from the reviewer\n\nAnd say why.\n\n### {id}#2 on \
             the review, dismissed, by rfd's delegated review, dismissed by the reviewer\n\nToo \
             short.\n\n#### Reply from the reviewer\n\nIt's long on purpose.\n"
        )
    );
    assert_eq!(
        ran(&messages).text,
        format!(
            "Delegated review 2 on {CONVERSATION}.\nDelegated review 2 completed: 0 proposals.\n"
        )
    );
}

/// The pass that sends an endorsed proposal says who wrote it and that the
/// reviewer endorsed it, with their note under it; a shared dismissal asks for
/// the assistant's view; a dismissal kept back isn't sent.
#[test]
fn a_pass_says_who_wrote_a_delegated_comment_and_how_it_was_answered() {
    let root = workspace();
    let id = start(root.path());
    delegated(root.path(), &id);
    run_args(root.path(), &[
        "endorse",
        &format!("{id}#1"),
        "-m",
        "And say why.",
    ]);
    run_args(root.path(), &[
        "dismiss",
        &format!("{id}#2"),
        "--share",
        "-m",
        "I think it's fine.",
    ]);

    let messages = session(vec![
        init_step(root.path(), &["submit", &id]),
        created(),
        completed(QueryOutcome::Finished),
    ]);

    let content = &query_of(&messages).content;
    let comments = content
        .split_once("\n## Comments\n")
        .map_or("", |(_, comments)| comments);
    assert_eq!(
        comments,
        format!(
            "\n### {id}#1 at docs/a.md:3:1-3:6, by rfd's delegated review, endorsed by the \
             reviewer\n\n> First\n\nName it.\n\n#### The reviewer's note\n\nAnd say why.\n\n### \
             {id}#2 on the review, by rfd's delegated review, dismissed by the reviewer, who asks \
             for your view on the dismissal\n\nToo short.\n\n#### The reviewer's note\n\nI think \
             it's fine.\n"
        )
    );
}

/// The pass that sends a referred proposal says the reviewer referred it, with
/// their note under it, and the delegate's next run hears that it was sent for
/// the assistant to evaluate.
#[test]
fn a_referred_proposal_is_sent_for_the_assistant_to_evaluate() {
    let root = workspace();
    let id = start(root.path());
    delegated(root.path(), &id);

    let referred = run_args(root.path(), &[
        "refer",
        &format!("{id}#1"),
        "-m",
        "Is this right?",
    ]);
    run_args(root.path(), &["dismiss", &format!("{id}#2")]);
    let shown = run_args(root.path(), &["show", &id]);
    let messages = session(vec![
        init_step(root.path(), &["submit", &id]),
        created(),
        completed(QueryOutcome::Finished),
    ]);
    let later = session(vec![
        init_with(root.path(), &["delegate", &id], profiled()),
        answered(QueryOutcome::Finished, None),
    ]);

    assert_eq!(
        (referred.code, referred.text),
        (0, format!("Referred {id}#1.\n"))
    );
    // Matched as a line, since the lines around it carry the time it ran at.
    assert!(
        shown.text.contains(
            "\nProposed by rfd in delegated review 1, referred by the reviewer to the assistant\n"
        ),
        "{}",
        shown.text
    );
    let content = &query_of(&messages).content;
    let comments = content
        .split_once("\n## Comments\n")
        .map_or("", |(_, comments)| comments);
    assert_eq!(
        comments,
        format!(
            "\n### {id}#1 at docs/a.md:3:1-3:6, by rfd's delegated review, referred by the \
             reviewer for evaluation\n\nThe reviewer has not judged this finding and does not \
             stand behind it. Evaluate it and reply with what you find; do not edit files for it \
             until the reviewer asks for the change.\n\n> First\n\nName it.\n\n#### The \
             reviewer's note\n\nIs this right?\n"
        )
    );
    let fates = query_of(&later)
        .content
        .split_once("valid.\n\n")
        .and_then(|(_, rest)| rest.split_once("\n\n## Comments\n"))
        .map_or_else(String::new, |(fates, _)| fates.to_owned());
    assert_eq!(
        fates,
        format!(
            "- {id}#1: referred by the reviewer, and sent to the assistant to evaluate\n- {id}#2: \
             dismissed by the reviewer"
        )
    );
}

/// `refer --edit` lets the assistant edit files for the proposals: the pass
/// says the reviewer referred them with edits allowed, with the instruction
/// that allows them under each heading, and the delegate's next run hears that
/// they were sent for the assistant to act on.
#[test]
fn a_proposal_referred_with_edits_is_sent_for_the_assistant_to_act_on() {
    let root = workspace();
    let id = start(root.path());
    delegated(root.path(), &id);

    let referred = run_args(root.path(), &["refer", "--all", &id, "--edit"]);
    let shown = run_args(root.path(), &["show", &id]);
    let messages = session(vec![
        init_step(root.path(), &["submit", &id]),
        created(),
        completed(QueryOutcome::Finished),
    ]);
    let later = session(vec![
        init_with(root.path(), &["delegate", &id], profiled()),
        answered(QueryOutcome::Finished, None),
    ]);

    assert_eq!(
        (referred.code, referred.text),
        (
            0,
            format!(
                "Referred, with edits allowed, {id}#1.\nReferred, with edits allowed, {id}#2.\n"
            )
        )
    );
    // Matched as a line, since the lines around it carry the time it ran at.
    assert!(
        shown.text.contains(
            "\nProposed by rfd in delegated review 1, referred by the reviewer to the assistant, \
             with edits allowed\n"
        ),
        "{}",
        shown.text
    );
    let content = &query_of(&messages).content;
    let comments = content
        .split_once("\n## Comments\n")
        .map_or("", |(_, comments)| comments);
    assert_eq!(
        comments,
        format!(
            "\n### {id}#1 at docs/a.md:3:1-3:6, by rfd's delegated review, referred by the \
             reviewer, with edits allowed\n\nThe reviewer has not judged this finding and does \
             not stand behind it. Judge it on its merits: when it holds, edit the files for it \
             and reply with the appropriate verdict; otherwise, decline and explain why.\n\n> \
             First\n\nName it.\n\n### {id}#2 on the review, by rfd's delegated review, referred \
             by the reviewer, with edits allowed\n\nThe reviewer has not judged this finding and \
             does not stand behind it. Judge it on its merits: when it holds, edit the files for \
             it and reply with the appropriate verdict; otherwise, decline and explain \
             why.\n\nToo short.\n"
        )
    );
    let fates = query_of(&later)
        .content
        .split_once("valid.\n\n")
        .and_then(|(_, rest)| rest.split_once("\n\n## Comments\n"))
        .map_or_else(String::new, |(fates, _)| fates.to_owned());
    assert_eq!(
        fates,
        format!(
            "- {id}#1: referred by the reviewer, and sent to the assistant to act on\n- {id}#2: \
             referred by the reviewer, and sent to the assistant to act on"
        )
    );
}

/// The pass includes the evaluation instruction on a referred comment only
/// until the assistant replies.
/// Once the reviewer responds in the thread, the next pass sends only the
/// reviewer's reply.
#[test]
fn a_referred_proposal_omits_the_evaluation_instruction_after_the_assistant_replies() {
    let root = workspace();
    let id = start(root.path());
    delegated(root.path(), &id);
    run_args(root.path(), &["refer", &format!("{id}#1")]);
    run_args(root.path(), &["dismiss", &format!("{id}#2")]);
    let first = session(vec![
        init_step(root.path(), &["submit", &id]),
        created(),
        replying(
            root.path(),
            json!({ "comment": format!("{id}#1"), "verdict": "ask", "body": "It holds." }),
        ),
        completed(QueryOutcome::Finished),
    ]);
    run_args(root.path(), &["reply", &format!("{id}#1"), "Then name it."]);

    let second = session(vec![
        init_step(root.path(), &["submit", &id]),
        completed(QueryOutcome::Finished),
    ]);

    let instruction = "The reviewer has not judged this finding";
    assert!(
        query_of(&first).content.contains(instruction),
        "{}",
        query_of(&first).content
    );
    let content = &query_of(&second).content;
    assert!(!content.contains(instruction), "{content}");
    assert!(content.ends_with("\n\nThen name it.\n"), "{content}");
}

/// A reason given to the delegate on a dismissal stays with the reviewer when
/// the proposal is reopened and endorsed: the pass sends it with no note.
#[test]
fn a_reason_on_a_reopened_dismissal_is_not_sent() {
    let root = workspace();
    let id = start(root.path());
    delegated(root.path(), &id);
    run_args(root.path(), &[
        "dismiss",
        &format!("{id}#1"),
        "-m",
        "Out of scope.",
    ]);
    run_args(root.path(), &["reopen", &format!("{id}#1")]);
    run_args(root.path(), &["endorse", &format!("{id}#1")]);
    run_args(root.path(), &["dismiss", &format!("{id}#2")]);

    let messages = session(vec![
        init_step(root.path(), &["submit", &id]),
        created(),
        completed(QueryOutcome::Finished),
    ]);

    let content = &query_of(&messages).content;
    let comments = content
        .split_once("\n## Comments\n")
        .map_or("", |(_, comments)| comments);
    assert_eq!(
        comments,
        format!(
            "\n### {id}#1 at docs/a.md:3:1-3:6, by rfd's delegated review, endorsed by the \
             reviewer\n\n> First\n\nName it.\n"
        )
    );
}

/// A `review_reply` call from [`CONVERSATION`], made while a pass runs.
pub(super) fn replying(root: &Utf8Path, arguments: Value) -> Step {
    let root = root.to_path_buf();

    Step::Act(Box::new(move || {
        let ran = ran(&tool_call(&root, "reply", arguments));
        assert_eq!(ran.code, 0, "{:?}", ran.reason);
    }))
}

/// The delegate answers the assistant's decline in the thread it declined in,
/// and once the reviewer endorses that reply, the next pass sends the thread
/// with the delegate's reply and the reviewer's note under it.
#[test]
fn a_delegate_replies_in_a_thread_the_assistant_answered() {
    let root = workspace();
    let id = start(root.path());
    delegated(root.path(), &id);
    run_args(root.path(), &["endorse", "--all", &id]);
    session(vec![
        init_step(root.path(), &["submit", &id]),
        created(),
        replying(
            root.path(),
            json!({ "comment": format!("{id}#1"), "verdict": "decline", "body": "It is named." }),
        ),
        replying(
            root.path(),
            json!({ "comment": format!("{id}#2"), "verdict": "accept", "body": "Lengthened." }),
        ),
        completed(QueryOutcome::Finished),
    ]);
    session(vec![
        init_with(root.path(), &["delegate", &id], profiled()),
        proposing(
            root.path(),
            json!({ "review": id, "comment": format!("{id}#1"), "body": "It still says First." }),
        ),
        answered(QueryOutcome::Finished, None),
    ]);
    run_args(root.path(), &[
        "endorse",
        &format!("{id}#3"),
        "-m",
        "Agreed.",
    ]);

    let messages = session(vec![
        init_step(root.path(), &["submit", &id]),
        completed(QueryOutcome::Finished),
    ]);

    let content = &query_of(&messages).content;
    let comments = content
        .split_once("\n## Comments\n")
        .map_or("", |(_, comments)| comments);
    assert_eq!(
        comments,
        format!(
            "\n### {id}#1 at docs/a.md:3:1-3:6, by rfd's delegated review, endorsed by the \
             reviewer\n\n> First\n\n#### Reply by rfd's delegated review, endorsed by the \
             reviewer\n\nIt still says First.\n\n#### The reviewer's note\n\nAgreed.\n"
        )
    );
    let shown = run_json(root.path(), &["show", &id]);
    assert_eq!(shown["comments"].as_array().map(Vec::len), Some(2));
    assert_eq!(
        shown["comments"][0]["replies"][1]["proposal"]["delegation"],
        2
    );
}

/// A referred reply joins its target thread with the evaluation instruction
/// under its heading.
#[test]
fn a_referred_reply_is_sent_into_its_thread_for_evaluation() {
    let root = workspace();
    let id = start(root.path());
    delegated(root.path(), &id);
    run_args(root.path(), &["endorse", "--all", &id]);
    session(vec![
        init_step(root.path(), &["submit", &id]),
        created(),
        replying(
            root.path(),
            json!({ "comment": format!("{id}#1"), "verdict": "decline", "body": "It is named." }),
        ),
        replying(
            root.path(),
            json!({ "comment": format!("{id}#2"), "verdict": "accept", "body": "Lengthened." }),
        ),
        completed(QueryOutcome::Finished),
    ]);
    session(vec![
        init_with(root.path(), &["delegate", &id], profiled()),
        proposing(
            root.path(),
            json!({ "review": id, "comment": format!("{id}#1"), "body": "It still says First." }),
        ),
        answered(QueryOutcome::Finished, None),
    ]);
    run_args(root.path(), &[
        "refer",
        &format!("{id}#3"),
        "-m",
        "Does it?",
    ]);

    let messages = session(vec![
        init_step(root.path(), &["submit", &id]),
        completed(QueryOutcome::Finished),
    ]);

    let content = &query_of(&messages).content;
    let comments = content
        .split_once("\n## Comments\n")
        .map_or("", |(_, comments)| comments);
    assert_eq!(
        comments,
        format!(
            "\n### {id}#1 at docs/a.md:3:1-3:6, by rfd's delegated review, endorsed by the \
             reviewer\n\n> First\n\n#### Reply by rfd's delegated review, referred by the \
             reviewer for evaluation\n\nThe reviewer has not judged this finding and does not \
             stand behind it. Evaluate it and reply with what you find; do not edit files for it \
             until the reviewer asks for the change.\n\nIt still says First.\n\n#### The \
             reviewer's note\n\nDoes it?\n"
        )
    );
}

/// A dismissal the reviewer keeps back never reaches the assistant.
#[test]
fn a_dismissal_kept_back_is_not_sent() {
    let root = workspace();
    let id = start(root.path());
    delegated(root.path(), &id);
    run_args(root.path(), &["dismiss", "--all", &id]);

    let refused = run_args(root.path(), &["submit", &id]);

    assert_eq!(
        (refused.code, refused.reason),
        (
            1,
            Some(format!(
                "{id} has nothing to send: no draft, and no comment waiting on the assistant. \
                 Pass `-m` to send a message on its own."
            ))
        )
    );
}

/// The profiles list as the browser's picker offers them, the default marked;
/// with none configured, the listing says how to add one.
#[test]
fn the_profiles_list_with_their_labels_and_the_default() {
    let root = workspace();
    let options = Map::from_iter([(
        "delegate".to_owned(),
        json!({
            "default": "security",
            "profiles": {
                "rfd": { "label": "RFD review" },
                "security": { "cfg": ["personas/security"] },
            },
        }),
    )]);

    let listed = ran(&session(vec![init_with(
        root.path(),
        &["profiles"],
        options,
    )]));
    let none = run_args(root.path(), &["profiles"]);

    assert_eq!(
        (listed.code, listed.text),
        (
            0,
            "rfd       RFD review\nsecurity  security  (default)\n".to_owned()
        )
    );
    assert_eq!(
        (none.code, none.text, none.chrome),
        (
            0,
            String::new(),
            "No delegated review profile is configured; add one under \
             `plugins.command.review.options.delegate.profiles`.\n"
                .to_owned()
        )
    );
}

#[test]
fn a_delegated_review_needs_a_profile() {
    let root = workspace();
    let id = start(root.path());

    let ran = run_args(root.path(), &["delegate", &id]);

    assert_eq!(
        (ran.code, ran.reason.as_deref()),
        (
            1,
            Some(
                "No delegated review profile is configured; add one under \
                 `plugins.command.review.options.delegate.profiles`, as in `[...profiles.rfd] cfg \
                 = [\"personas/rfd-reviewer\"]`."
            )
        )
    );
}

/// Only the delegated review's conversation proposes, and only while it runs.
#[test]
fn a_proposal_from_outside_a_delegated_review_is_refused() {
    let root = workspace();
    let id = start(root.path());

    let outcome = match tool_call(
        root.path(),
        "propose",
        json!({ "review": id, "body": "Hm." }),
    )
    .as_slice()
    {
        [_, PluginToHost::ToolOutcome(outcome), _] => outcome.outcome.clone(),
        other => panic!("expected an outcome, got {other:?}"),
    };

    assert_eq!(
        outcome["message"],
        format!(
            "No delegated review of {id} runs in this conversation; `review_propose` writes only \
             during one."
        )
    );
}

/// The read tools answer the delegate, which runs in a conversation of its own.
#[test]
fn the_delegate_reads_the_review() {
    let root = workspace();
    let id = start(root.path());
    delegated(root.path(), &id);

    let outcome = match tool_call(
        root.path(),
        "show",
        json!({ "review": id, "comment": format!("{id}#2") }),
    )
    .as_slice()
    {
        [_, PluginToHost::ToolOutcome(outcome), _] => outcome.outcome.clone(),
        other => panic!("expected an outcome, got {other:?}"),
    };

    let text = outcome["content"].as_str().unwrap_or_default();
    assert!(
        text.starts_with(&format!("## {id}#2 (proposed)\n\nOn the review, by rfd")),
        "{outcome}"
    );
    assert!(
        text.contains("Proposed by rfd in delegated review 1\n"),
        "{outcome}"
    );
}
