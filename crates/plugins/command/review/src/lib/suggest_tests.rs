//! End-to-end tests for `jp review apply` and `jp review reject`.

use pretty_assertions::assert_eq;

use super::*;

fn suggest_reply(root: &Utf8Path, id: &str, quote: &str, replacement: &str) -> Step {
    let root = root.to_path_buf();
    let arguments = json!({
        "comment": format!("{id}#1"),
        "verdict": "suggest",
        "body": "Like this.",
        "lines": "3",
        "quote": quote,
        "suggestion": replacement,
    });

    Step::Act(Box::new(move || {
        let ran = ran(&tool_call(&root, "reply", arguments));
        assert_eq!(ran.code, 0, "{:?}", ran.reason);
    }))
}

fn review_with_suggestion(root: &Utf8Path) -> String {
    let id = commented(root);
    session(vec![
        init_step(root, &["submit", &id]),
        created(),
        suggest_reply(root, &id, "First", "Opening"),
        completed(QueryOutcome::Finished),
    ]);

    id
}

fn reported_suggestions(root: &Utf8Path, id: &str) -> String {
    let messages = session(vec![
        init_step(root, &["submit", id, "-m", "Go on."]),
        completed(QueryOutcome::Finished),
    ]);

    query_of(&messages)
        .content
        .split_once("\n## Your suggestions\n")
        .map_or_else(String::new, |(_, told)| told.to_owned())
}

#[test]
fn the_reviewer_applies_a_suggestion_the_assistant_made() {
    let root = workspace();
    let id = review_with_suggestion(root.path());
    let file = root.path().join("docs/a.md");
    assert_eq!(fs::read_to_string(&file).unwrap(), SOURCE);

    let applied = run_args(root.path(), &["apply", &format!("{id}#1")]);

    assert_eq!(
        (applied.code, applied.text),
        (
            0,
            format!(
                "Applied the suggestion on {id}#1 at docs/a.md:3:1-3:8 and resolved the comment.\n"
            )
        )
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "# Title\n\nOpening line.\nSecond line.\n"
    );
    let shown = run_json(root.path(), &["show", &id]);
    let comment = &shown["comments"][0];
    assert_eq!(comment["status"], "resolved");
    assert_eq!(
        comment["replies"][0]["change"]["anchor"]["range"],
        "3:1-3:8"
    );
    assert_eq!(comment["replies"][0]["suggestion"]["pending"], Value::Null);
    assert!(comment["replies"][0]["suggestion"]["applied_at"].is_string());
    assert_eq!(
        reported_suggestions(root.path(), &id),
        format!(
            "\nThe reviewer acted on your suggestions. Applied suggestions are in the files as \
             you wrote them, and rejected suggestions left the files unchanged; each resolved its \
             comment.\n\n- {id}#1: applied\n"
        )
    );
    assert_eq!(
        reported_suggestions(root.path(), &id),
        "",
        "each suggestion outcome is reported once, in the following pass"
    );
}

#[test]
fn the_reviewer_rejects_a_suggestion_and_takes_it_back() {
    let root = workspace();
    let id = review_with_suggestion(root.path());
    let file = root.path().join("docs/a.md");
    let comment = format!("{id}#1");

    let rejected = run_args(root.path(), &["reject", &comment]);
    let again = run_args(root.path(), &["reject", &comment]);

    assert_eq!(
        (rejected.code, rejected.text),
        (
            0,
            format!("Rejected the suggestion on {comment} and resolved the comment.\n")
        )
    );
    assert_eq!(
        (again.code, again.reason),
        (1, Some(format!("{comment} is resolved.")))
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), SOURCE);
    assert_eq!(
        run_json(root.path(), &["show", &id])["comments"][0]["status"],
        "resolved"
    );
    assert_eq!(
        reported_suggestions(root.path(), &id).lines().last(),
        Some(format!("- {comment}: rejected").as_str())
    );

    assert_eq!(run_args(root.path(), &["reopen", &comment]).code, 0);
    assert_eq!(run_args(root.path(), &["apply", &comment]).code, 0);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "# Title\n\nOpening line.\nSecond line.\n"
    );
}

#[test]
fn a_suggestion_on_text_that_changed_is_not_applied() {
    let root = workspace();
    let id = review_with_suggestion(root.path());
    let file = root.path().join("docs/a.md");
    let edited = "# Title\n\nFirst line, edited.\nSecond line.\n";
    fs::write(&file, edited).unwrap();

    let refused = run_args(root.path(), &["apply", &format!("{id}#1")]);

    assert_eq!(
        (refused.code, refused.reason),
        (
            1,
            Some(format!(
                "The text targeted by the suggestion on {id}#1 has changed since it was \
                 suggested; reply in the thread to ask for a new suggestion."
            ))
        )
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), edited);
    assert_eq!(
        run_json(root.path(), &["show", &id])["comments"][0]["status"],
        "open"
    );
}

#[test]
fn a_questioned_suggestion_is_refined_and_then_applied() {
    let root = workspace();
    let id = review_with_suggestion(root.path());
    let comment = format!("{id}#1");
    assert_eq!(
        run_args(root.path(), &["reply", &comment, "Shorter?"]).code,
        0
    );

    let held = run_args(root.path(), &["apply", &comment]);
    session(vec![
        init_step(root.path(), &["submit", &id]),
        suggest_reply(root.path(), &id, "First", "Top"),
        completed(QueryOutcome::Finished),
    ]);
    let before = run_json(root.path(), &["show", &id]);
    let applied = run_args(root.path(), &["apply", &comment]);

    assert_eq!(
        (held.code, held.reason),
        (
            1,
            Some(format!(
                "{comment} holds a draft reply; withdraw it before resolving the comment."
            ))
        )
    );
    let replies = &before["comments"][0]["replies"];
    assert_eq!(replies[0]["suggestion"]["pending"], Value::Null);
    assert_eq!(replies[2]["suggestion"]["pending"], true);
    assert_eq!(applied.code, 0, "{:?}", applied.reason);
    assert_eq!(
        fs::read_to_string(root.path().join("docs/a.md")).unwrap(),
        "# Title\n\nTop line.\nSecond line.\n"
    );
}

#[test]
fn a_suggestion_is_not_applied_while_a_pass_runs() {
    let root = workspace();
    let id = commented(root.path());
    let (path, review) = (root.path().to_owned(), id.clone());

    session(vec![
        init_step(root.path(), &["submit", &id]),
        created(),
        suggest_reply(root.path(), &id, "First", "Opening"),
        Step::Act(Box::new(move || {
            let refused = run_args(&path, &["apply", &format!("{review}#1")]);
            assert_eq!(
                (refused.code, refused.reason),
                (1, Some(format!("Pass 1 of {review} has not ended.")))
            );
        })),
        completed(QueryOutcome::Finished),
    ]);

    assert_eq!(
        fs::read_to_string(root.path().join("docs/a.md")).unwrap(),
        SOURCE
    );
}
