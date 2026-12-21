use std::fs;

use camino_tempfile::tempdir;
use jp_process::MockProcessRunner;
use jp_tool::Outcome;

use super::*;

const UNMERGED: &[&str] = &["diff", "--name-only", "--diff-filter=U", "-z"];

const MARKER_SIZE: &[&str] = &["check-attr", "--stdin", "-z", "conflict-marker-size"];

fn error_message(outcome: Outcome) -> String {
    let Outcome::Error { message, .. } = outcome else {
        panic!("expected an error, got {outcome:?}");
    };
    message
}

#[test]
fn a_merged_file_is_staged_and_the_rest_are_reported() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("a.rs"), "fn a() {}\n").unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(UNMERGED)
        .returns_success("a.rs\0b.rs\0")
        .expect("git")
        .args(MARKER_SIZE)
        .returns_success("a.rs\0conflict-marker-size\0unspecified\0")
        .expect("git")
        .args(&["--literal-pathspecs", "add", "--all", "--", "a.rs"])
        .returns_success("");

    let content = git_resolve_impl(dir.path(), &["a.rs".to_owned()], Take::Merged, &runner, &[])
        .unwrap()
        .unwrap_content();

    assert_eq!(
        content,
        "Resolved: a.rs. Unresolved conflicts remaining: b.rs."
    );
}

/// When the file is absent from the working tree, there are no markers and `add
/// --all` stages the deletion.
#[test]
fn a_missing_file_resolves_to_the_deletion() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(UNMERGED)
        .returns_success("gone.rs\0")
        .expect("git")
        .args(MARKER_SIZE)
        .returns_success("gone.rs\0conflict-marker-size\0unspecified\0")
        .expect("git")
        .args(&["--literal-pathspecs", "add", "--all", "--", "gone.rs"])
        .returns_success("");

    let content = git_resolve_impl(
        dir.path(),
        &["gone.rs".to_owned()],
        Take::Merged,
        &runner,
        &[],
    )
    .unwrap()
    .unwrap_content();

    assert_eq!(
        content,
        "Resolved: gone.rs. Unresolved conflicts remaining: none."
    );
}

#[test]
fn taking_a_side_checks_it_out_before_staging() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(UNMERGED)
        .returns_success("a.rs\0b.rs\0")
        .expect("git")
        .args(&[
            "--literal-pathspecs",
            "checkout",
            "--theirs",
            "--",
            "a.rs",
            "b.rs",
        ])
        .returns_success("")
        .expect("git")
        .args(&["--literal-pathspecs", "add", "--all", "--", "a.rs", "b.rs"])
        .returns_success("");

    let content = git_resolve_impl(
        dir.path(),
        &["a.rs".to_owned(), "b.rs".to_owned()],
        Take::Theirs,
        &runner,
        &[],
    )
    .unwrap()
    .unwrap_content();

    assert_eq!(
        content,
        "Resolved: a.rs, b.rs. Unresolved conflicts remaining: none."
    );
}

/// Taking a side that has no version in the conflict (such as `ours` for a file
/// deleted upstream) fails checkout without staging.
#[test]
fn a_failed_checkout_is_reported_without_staging() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(UNMERGED)
        .returns_success("a.rs\0")
        .expect("git")
        .args(&["--literal-pathspecs", "checkout", "--ours", "--", "a.rs"])
        .returns_error("error: path 'a.rs' does not have our version");

    let content = git_resolve_impl(dir.path(), &["a.rs".to_owned()], Take::Ours, &runner, &[])
        .unwrap()
        .unwrap_content();

    assert_eq!(content, indoc::indoc! {"
        <git_resolve>
            <stderr>error: path 'a.rs' does not have our version</stderr>
            <status>1</status>
        </git_resolve>"
    });
}

#[test]
fn refuses_a_file_that_still_has_conflict_markers() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("a.rs"),
        "<<<<<<< HEAD\nours\n||||||| base\nbase\n=======\ntheirs\n>>>>>>> abc1234\n",
    )
    .unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(UNMERGED)
        .returns_success("a.rs\0")
        .expect("git")
        .args(MARKER_SIZE)
        .returns_success("a.rs\0conflict-marker-size\0unspecified\0");

    let outcome =
        git_resolve_impl(dir.path(), &["a.rs".to_owned()], Take::Merged, &runner, &[]).unwrap();

    assert_eq!(
        error_message(outcome),
        "Conflict markers remain in: a.rs. Remove them first, or set `take` to `ours` or `theirs`."
    );
}

/// The second path sets `conflict-marker-size=12`, so seven-character markers
/// in it are content and twelve-character ones are conflicts.
#[test]
fn each_path_is_checked_with_its_own_marker_size() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("a.rs"), "fn a() {}\n").unwrap();
    fs::write(
        dir.path().join("b.md"),
        "<<<<<<< not a marker\n<<<<<<<<<<<< HEAD\nours\n>>>>>>>>>>>> abc1234\n",
    )
    .unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(UNMERGED)
        .returns_success("a.rs\0b.md\0")
        .expect("git")
        .args(MARKER_SIZE)
        .returns_success(
            "a.rs\0conflict-marker-size\0unspecified\0b.md\0conflict-marker-size\x0012\0",
        );

    let outcome = git_resolve_impl(
        dir.path(),
        &["a.rs".to_owned(), "b.md".to_owned()],
        Take::Merged,
        &runner,
        &[],
    )
    .unwrap();

    assert_eq!(
        error_message(outcome),
        "Conflict markers remain in: b.md. Remove them first, or set `take` to `ours` or `theirs`."
    );
}

/// Staging a non-conflicted path would include unrelated changes in the
/// replayed commit.
#[test]
fn refuses_a_path_that_is_not_in_conflict() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(UNMERGED)
        .returns_success("a.rs\0");

    let outcome = git_resolve_impl(
        dir.path(),
        &["a.rs".to_owned(), "clean.rs".to_owned()],
        Take::Merged,
        &runner,
        &[],
    )
    .unwrap();

    assert_eq!(
        error_message(outcome),
        "Not in conflict: clean.rs. Paths with unresolved conflicts: a.rs."
    );
}

#[test]
fn conflict_markers_are_found_at_the_start_of_a_line() {
    assert!(has_conflict_markers(b"a\n<<<<<<< HEAD\nb\n", 7));
    assert!(has_conflict_markers(b"||||||| parent of abc1234\r\n", 7));
    assert!(has_conflict_markers(b"x\n>>>>>>> abc1234 (change a)", 7));
    assert!(has_conflict_markers(b"<<<<<<<<<<<< HEAD\n", 12));
}

#[test]
fn markers_of_another_size_are_not_conflicts() {
    assert!(!has_conflict_markers(b"<<<<<<< HEAD\n", 12));
    assert!(!has_conflict_markers(b"<<<<<<<<<<<< HEAD\n", 7));
}

#[test]
fn heading_underlines_and_quoted_markers_are_not_conflicts() {
    assert!(!has_conflict_markers(b"Title\n=======\n", 7));
    assert!(!has_conflict_markers(b"let s = \"<<<<<<< HEAD\";\n", 7));
    assert!(!has_conflict_markers(b"", 7));
}
