//! End-to-end tests for `jp review rename` and the `review_rename` tool.

use pretty_assertions::assert_eq;

use super::*;

/// Move `docs/a.md` to `docs/b.md` in the workspace at `root`, as it is.
fn move_file(root: &Utf8Path) {
    fs::rename(root.join("docs/a.md"), root.join("docs/b.md")).unwrap();
}

/// What `show` warns of while `docs/a.md` is gone and no rename is recorded.
fn gone(id: &str) -> String {
    format!(
        "Warning: docs/a.md is gone from the working tree. If it moved, record where with `jp \
         review rename {id} docs/a.md <NEW-PATH>`.\n"
    )
}

/// The case the command exists for: a tracked file moved outside the review.
/// `show` says how to record it, and once recorded the comment on the file is
/// on the same text under the new path.
#[test]
fn a_file_moved_outside_the_review_is_followed_once_its_rename_is_recorded() {
    let root = workspace();
    let id = commented(root.path());
    move_file(root.path());

    let lost = run_args(root.path(), &["show", &id]);
    let renamed = run_args(root.path(), &["rename", &id, "docs/a.md", "docs/b.md"]);
    let found = run_init(init_message(
        root.path(),
        &["show", &id],
        OutputFormat::Json,
        Map::new(),
    ));

    assert_eq!(lost.chrome, gone(&id));
    assert_eq!(
        (renamed.code, renamed.reason, renamed.text),
        (
            0,
            None,
            format!("Renamed docs/a.md to docs/b.md in {id}, as version 2.\n")
        )
    );
    assert_eq!(found.chrome, "");
    let shown: Value = serde_json::from_str(&found.text).unwrap();
    assert_eq!(shown["files"], json!(["docs/b.md"]));
    assert_eq!(
        shown["comments"][0]["anchor"],
        json!({
            "version": 1,
            "path": "docs/b.md",
            "range": "3:1-3:6",
            "projected": { "version": 2, "range": "3:1-3:6", "bytes": [9, 14] },
            "outdated": false
        })
    );
    assert_eq!(shown["comments"][0]["excerpt"], "First");
}

#[test]
fn a_rename_prints_json_under_a_json_format() {
    let root = workspace();
    let id = start(root.path());
    move_file(root.path());

    let renamed = run_json(root.path(), &["rename", &id, "docs/a.md", "docs/b.md"]);

    assert_eq!(
        renamed,
        json!({ "review": id, "from": "docs/a.md", "to": "docs/b.md", "version": 2 })
    );
}

/// After the rename, the path the file had still names it where a path is
/// typed.
#[test]
fn the_old_path_still_names_the_file_in_a_command() {
    let root = workspace();
    let id = start(root.path());
    move_file(root.path());
    run_args(root.path(), &["rename", &id, "docs/a.md", "docs/b.md"]);

    let commented = run_json(root.path(), &[
        "comment",
        &id,
        "--at",
        "docs/a.md:4",
        "Shorter.",
    ]);

    assert_eq!(commented["anchor"]["path"], "docs/b.md");
    assert_eq!(commented["excerpt"], "Second line.");
}

/// The assistant moves the file during a pass and records it, so the pass ends
/// with the file in the review, and the next pass names it by its new path and
/// says that it moved.
#[test]
fn the_assistant_records_a_rename_and_the_next_pass_says_so() {
    let root = workspace();
    let id = commented(root.path());
    let (path, review) = (root.path().to_owned(), id.clone());

    let first = session(vec![
        init_step(root.path(), &["submit", &id]),
        created(),
        Step::Act(Box::new(move || {
            move_file(&path);
            let answered = tool_call(
                &path,
                "rename",
                json!({ "review": review, "from": "docs/a.md", "to": "docs/b.md" }),
            );
            match answered.get(1) {
                Some(PluginToHost::ToolOutcome(outcome)) => assert_eq!(
                    outcome.outcome,
                    json!({
                        "type": "success",
                        "content": format!(
                            "Renamed docs/a.md to docs/b.md in {review}, as version 2. The \
                             review tracks the file under its new path; name it by that path \
                             from here on."
                        )
                    })
                ),
                other => panic!("expected an outcome, got {other:?}"),
            }
        })),
        completed(QueryOutcome::Finished),
    ]);
    let second = session(vec![
        init_step(root.path(), &["submit", &id, "-m", "Go on."]),
        completed(QueryOutcome::Finished),
    ]);

    let first = ran(&first);
    assert_eq!(
        (first.code, first.reason, first.text),
        (
            0,
            None,
            format!(
                "Pass 1 on a new conversation, {CONVERSATION}.\nNo file changed.\nNo reply to #1; \
                 the next submit sends it again.\n"
            )
        )
    );
    assert_eq!(
        query_of(&second).content,
        format!(
            "# Review {id}, pass 2

Go on.

## Renamed files

These files moved since you last read them. The review tracks each under its new path: the changes \
             and comments below name it by that path, and so should your tool calls.

- docs/a.md is now docs/b.md

## Comments

### {id}#1 at docs/b.md:3:1-3:6

> First

Name it.
"
        )
    );
}

/// A delegate that read the file under its old path is told, on its next run,
/// the path the review tracks it under.
#[test]
fn a_delegates_later_run_is_told_of_a_rename() {
    let root = workspace();
    let id = start(root.path());
    let delegate = |steps: Vec<Step>| {
        let profiles = json!({ "profiles": { "rfd": { "cfg": ["review/delegate"] } } });
        let options = Map::from_iter([("delegate".to_owned(), profiles)]);
        let init = init_message(root.path(), &["delegate", &id], OutputFormat::Text, options);
        let mut session_steps = vec![Step::Send(HostToPlugin::Init(Box::new(init)))];
        session_steps.extend(steps);

        session(session_steps)
    };
    delegate(vec![created(), completed(QueryOutcome::Finished)]);
    move_file(root.path());
    run_args(root.path(), &["rename", &id, "docs/a.md", "docs/b.md"]);

    let later = delegate(vec![completed(QueryOutcome::Finished)]);

    assert_eq!(
        query_of(&later).content,
        format!(
            "# Review {id}, delegated review 2 (rfd)\n\n## Renamed files\n\nThese files moved \
             since you last read them. The review tracks each under its new path: the changes and \
             comments below name it by that path, and so should your tool calls.\n\n- docs/a.md \
             is now docs/b.md\n"
        )
    );
}

/// The assistant moved the file and recorded nothing: the pass still records
/// how it ended, and says how to put the file back in the review.
#[test]
fn a_pass_that_moved_a_file_without_recording_it_says_how_to() {
    let root = workspace();
    let id = commented(root.path());
    let path = root.path().to_owned();

    let messages = session(vec![
        init_step(root.path(), &["submit", &id]),
        created(),
        Step::Act(Box::new(move || move_file(&path))),
        completed(QueryOutcome::Finished),
    ]);

    let ran = ran(&messages);
    assert_eq!((ran.code, ran.reason), (0, None));
    assert!(ran.chrome.ends_with(&gone(&id)), "{}", ran.chrome);
    let stored = stored(root.path(), &id);
    assert_eq!(stored["passes"][0]["ended"]["outcome"], "completed");
    assert_eq!(stored["versions"][1]["files"], json!({ "docs/a.md": null }));
}
