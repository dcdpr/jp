use serde_json::json;

use super::*;

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const C: &str = "cccccccccccccccccccccccccccccccccccccccc";

fn commit(sha: &str, subject: &str) -> BranchCommit {
    BranchCommit {
        sha: sha.to_owned(),
        subject: subject.to_owned(),
    }
}

fn branch() -> Vec<BranchCommit> {
    vec![commit(A, "first"), commit(B, "second"), commit(C, "third")]
}

fn entry(value: serde_json::Value) -> TodoEntry {
    serde_json::from_value(value).unwrap()
}

fn plan(
    replayed: &[BranchCommit],
    upstream: &[BranchCommit],
    entries: &[(&str, TodoEntry)],
) -> Result<Todo, String> {
    let entries: Vec<(String, &TodoEntry)> = entries
        .iter()
        .map(|(sha, entry)| ((*sha).to_owned(), entry))
        .collect();
    plan_todo(replayed, upstream, &entries)
}

fn line(action: TodoAction, commit: &str, message: Option<&str>) -> TodoLine {
    TodoLine {
        action,
        commit: commit.to_owned(),
        message: message.map(str::to_owned),
    }
}

#[test]
fn keeps_each_entry_in_the_order_given() {
    let todo = plan(&branch(), &[], &[
        (C, entry(json!({"commit": "c", "action": "pick"}))),
        (
            A,
            entry(json!({"commit": "a", "action": "reword", "message": "feat: first"})),
        ),
        (
            B,
            entry(json!({"commit": "b", "action": "squash", "message": "feat: both"})),
        ),
    ])
    .unwrap();

    assert_eq!(todo, Todo {
        lines: vec![
            line(TodoAction::Pick, C, None),
            line(TodoAction::Reword, A, Some("feat: first")),
            line(TodoAction::Squash, B, Some("feat: both")),
        ],
        already_upstream: vec![],
    });
}

/// A reworded or squashed-with-message line names a copy of the commit that
/// carries the message, so the script itself never holds message text.
#[test]
fn lines_render_as_plain_todo_commands() {
    let rendered: Vec<String> = [
        line(TodoAction::Pick, A, None).render(A),
        line(TodoAction::Reword, A, Some("new")).render("copy"),
        line(TodoAction::Squash, A, None).render(A),
        line(TodoAction::Squash, A, Some("both")).render("copy"),
        line(TodoAction::Fixup, A, None).render(A),
        line(TodoAction::Drop, A, None).render(A),
    ]
    .into();

    assert_eq!(rendered, [
        format!("pick {A}"),
        "pick copy".to_owned(),
        format!("squash {A}"),
        "fixup -C copy".to_owned(),
        format!("fixup {A}"),
        format!("drop {A}"),
    ]);
}

#[test]
fn commits_the_upstream_already_has_are_left_out() {
    let todo = plan(&[commit(A, "first")], &[commit(B, "second")], &[
        (A, entry(json!({"commit": "a", "action": "pick"}))),
        (B, entry(json!({"commit": "b", "action": "pick"}))),
    ])
    .unwrap();

    assert_eq!(todo, Todo {
        lines: vec![line(TodoAction::Pick, A, None)],
        already_upstream: vec!["bbbbbbb (second)".to_owned()],
    });
}

/// Git drops commits omitted from the todo, so rejecting omissions prevents
/// accidental data loss.
#[test]
fn every_replayed_commit_needs_an_entry() {
    let result = plan(&branch(), &[], &[(
        A,
        entry(json!({"commit": "a", "action": "pick"})),
    )]);

    assert_eq!(
        result.unwrap_err(),
        "The todo omits bbbbbbb (second), ccccccc (third). List every commit being replayed, \
         using `drop` for commits to remove."
    );
}

#[test]
fn refuses_a_commit_that_is_not_being_replayed() {
    let result = plan(&[commit(A, "first")], &[], &[(
        B,
        entry(json!({"commit": "main~3", "action": "pick"})),
    )]);

    assert_eq!(
        result.unwrap_err(),
        "`main~3` is not one of the commits being replayed. Commits being replayed (oldest \
         first): aaaaaaa (first)."
    );
}

#[test]
fn refuses_a_commit_listed_twice() {
    let result = plan(&branch(), &[], &[
        (A, entry(json!({"commit": "a", "action": "pick"}))),
        (A, entry(json!({"commit": "HEAD~2", "action": "drop"}))),
    ]);

    assert_eq!(result.unwrap_err(), "`HEAD~2` is listed twice.");
}

#[test]
fn refuses_folding_the_first_commit_kept() {
    let result = plan(&branch(), &[], &[
        (A, entry(json!({"commit": "a", "action": "drop"}))),
        (B, entry(json!({"commit": "b", "action": "fixup"}))),
        (C, entry(json!({"commit": "c", "action": "pick"}))),
    ]);

    assert_eq!(
        result.unwrap_err(),
        "`fixup` of `b` has no earlier commit to fold into."
    );
}

#[test]
fn reword_needs_a_message() {
    let result = plan(&branch(), &[], &[(
        A,
        entry(json!({"commit": "a", "action": "reword", "message": "  "})),
    )]);

    assert_eq!(result.unwrap_err(), "`reword` on `a` requires a `message`.");
}

#[test]
fn pick_takes_no_message() {
    let result = plan(&branch(), &[], &[(
        A,
        entry(json!({"commit": "a", "action": "pick", "message": "new"})),
    )]);

    assert_eq!(
        result.unwrap_err(),
        "`pick` on `a` does not accept a `message`."
    );
}

/// `exec` would run a shell command; only the five actions are accepted.
#[test]
fn an_exec_action_is_rejected() {
    let result: Result<TodoEntry, _> =
        serde_json::from_value(json!({"commit": "a", "action": "exec"}));

    assert!(result.is_err());
}
