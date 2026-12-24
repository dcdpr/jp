use camino_tempfile::tempdir;
use jp_process::MockProcessRunner;

use super::*;

#[test]
fn set_and_true_mark_a_path_generated() {
    let stdout = "a.snap\0linguist-generated\0set\0b.snap\0linguist-generated\0true\0";

    let generated = parse_generated(stdout);

    assert_eq!(
        generated,
        HashSet::from(["a.snap".to_owned(), "b.snap".to_owned()])
    );
}

#[test]
fn unset_false_and_unspecified_leave_a_path_visible() {
    let stdout = concat!(
        "a.rs\0linguist-generated\0unset\0",
        "b.rs\0linguist-generated\0false\0",
        "c.rs\0linguist-generated\0unspecified\0",
    );

    assert_eq!(parse_generated(stdout), HashSet::new());
}

#[test]
fn paths_reach_git_on_stdin_nul_terminated() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(&["check-attr", "--stdin", "-z", "linguist-generated"])
        .returns_success("--all\0linguist-generated\0set\0");

    let generated = generated_paths(dir.path(), &["--all", "src/lib.rs"], &runner, &[])
        .unwrap()
        .unwrap();

    assert_eq!(generated, HashSet::from(["--all".to_owned()]));
    assert_eq!(
        runner.calls()[0].stdin.as_deref(),
        Some("--all\0src/lib.rs\0")
    );
}

#[test]
fn no_paths_runs_no_git() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::never_called();

    let generated = generated_paths(dir.path(), &[], &runner, &[])
        .unwrap()
        .unwrap();

    assert_eq!(generated, HashSet::new());
}

#[test]
fn a_failing_check_attr_is_reported() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(&["check-attr", "--stdin", "-z", "linguist-generated"])
        .returns_error("fatal: not a git repository\n");

    let outcome = generated_paths(dir.path(), &["a.rs"], &runner, &[]).unwrap();

    assert_eq!(
        outcome,
        Err("git check-attr failed: fatal: not a git repository".to_owned())
    );
}
