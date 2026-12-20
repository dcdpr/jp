use camino_tempfile::tempdir;
use jp_process::MockProcessRunner;
use jp_tool::Outcome;
use serde_json::json;

use super::*;

/// Run `request` against a runner that fails the test if git is started, so
/// only refusals reach the end.
fn refusal(action: RebaseAction, request: &RebaseRequest) -> String {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::never_called();
    let repo = Repo {
        root: dir.path(),
        runner: &runner,
        env: &[],
    };

    let outcome = git_rebase_impl(&repo, action, request, true).unwrap();
    let Outcome::Error { message, .. } = outcome else {
        panic!("expected an error, got {outcome:?}");
    };
    message
}

fn entry(commit: &str) -> TodoEntry {
    serde_json::from_value(json!({"commit": commit, "action": "pick"})).unwrap()
}

#[test]
fn starting_needs_an_upstream() {
    let request = RebaseRequest {
        onto: Some("origin/main".to_owned()),
        ..RebaseRequest::default()
    };

    assert_eq!(
        refusal(RebaseAction::Start, &request),
        "Starting a rebase needs the `upstream` to replay the branch onto."
    );
}

/// `--exec` runs a shell command after every replayed commit.
#[test]
fn refuses_a_revision_that_reads_as_an_option() {
    let request = RebaseRequest {
        upstream: Some("main".to_owned()),
        onto: Some("--exec=touch pwned".to_owned()),
        ..RebaseRequest::default()
    };

    assert_eq!(
        refusal(RebaseAction::Start, &request),
        "`--exec=touch pwned` is not a revision."
    );
}

#[test]
fn refuses_a_todo_commit_that_reads_as_an_option() {
    let request = RebaseRequest {
        upstream: Some("main".to_owned()),
        todo: Some(vec![entry("--output=pwned")]),
        ..RebaseRequest::default()
    };

    assert_eq!(
        refusal(RebaseAction::Start, &request),
        "`--output=pwned` is not a revision."
    );
}

#[test]
fn refuses_start_arguments_outside_of_starting() {
    let request = RebaseRequest {
        todo: Some(vec![entry("abc1234")]),
        ..RebaseRequest::default()
    };

    assert_eq!(
        refusal(RebaseAction::Continue, &request),
        "`upstream`, `onto`, and `todo` only apply when starting a rebase."
    );
}

#[test]
fn a_revision_belongs_to_the_longest_matching_remote() {
    let remotes = [
        "origin".to_owned(),
        "origin/mirror".to_owned(),
        "fork".to_owned(),
    ];

    assert_eq!(
        remotes_of(
            &[Some("origin/mirror/main~2"), Some("fork/topic")],
            &remotes
        ),
        vec!["origin/mirror", "fork"]
    );
}

#[test]
fn a_revision_without_a_remote_prefix_belongs_to_none() {
    let remotes = ["origin".to_owned()];

    assert_eq!(
        remotes_of(
            &[Some("main"), Some("originals/x"), Some("abc1234"), None],
            &remotes
        ),
        Vec::<&str>::new()
    );
}

#[test]
fn a_remote_named_by_both_revisions_is_listed_once() {
    let remotes = ["origin".to_owned()];

    assert_eq!(
        remotes_of(&[Some("origin/b"), Some("origin/main")], &remotes),
        vec!["origin"]
    );
}
