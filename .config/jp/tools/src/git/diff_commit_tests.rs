use camino_tempfile::tempdir;
use jp_process::{ExitCode, MockProcessRunner, ProcessOutput};

use super::*;

/// A runner answering `git show` with `diff`, and `git check-attr` with no
/// generated files.
fn answering(diff: impl Into<String>) -> MockProcessRunner {
    let diff = diff.into();
    MockProcessRunner::responding(move |spec| {
        let stdout = if spec.args.first().is_some_and(|arg| arg == "check-attr") {
            String::new()
        } else {
            diff.clone()
        };
        Ok(ProcessOutput {
            stdout,
            stderr: String::new(),
            status: ExitCode::success(),
        })
    })
}

/// A diff of a source file and a fixture.
fn diff_with_fixture() -> &'static str {
    "\
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1 +1 @@
-old
+new
diff --git a/tests/fixtures/a.snap b/tests/fixtures/a.snap
--- a/tests/fixtures/a.snap
+++ b/tests/fixtures/a.snap
@@ -1 +1 @@
-1
+2"
}

/// A runner answering `git show` for `paths` with [`diff_with_fixture`], and
/// `git check-attr` with the fixture generated.
fn showing_fixture(paths: &[&str]) -> MockProcessRunner {
    let mut args = vec!["show", "--format=", "--end-of-options", "abc123", "--"];
    args.extend(paths);

    MockProcessRunner::builder()
        .expect("git")
        .args(&args)
        .returns_success(diff_with_fixture())
        .expect("git")
        .args(&["check-attr", "--stdin", "-z", "linguist-generated"])
        .returns_success(concat!(
            "src/lib.rs\0linguist-generated\0unspecified\0",
            "tests/fixtures/a.snap\0linguist-generated\0set\0",
        ))
}

fn diff_paths(paths: &[&str], runner: &MockProcessRunner) -> String {
    let dir = tempdir().unwrap();

    git_diff_commit_impl(
        dir.path(),
        "abc123",
        paths,
        None,
        None,
        None,
        None,
        runner,
        &[],
    )
    .unwrap()
    .unwrap_content()
}

#[test]
fn generated_files_under_a_mixed_path_are_omitted_with_a_note() {
    let runner = showing_fixture(&["."]);

    let content = diff_paths(&["."], &runner);

    assert_eq!(
        content,
        concat!(
            "```diff\n",
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "--- a/src/lib.rs\n",
            "+++ b/src/lib.rs\n",
            "@@ -1 +1 @@\n",
            "-old\n",
            "+new\n",
            "```\n",
            "\n",
            "[Omitted generated files: tests/fixtures/a.snap (generated, 6 lines). Pass a path \
             covering only generated files to see their diff.]\n",
            "\n",
        )
    );
}

#[test]
fn a_path_covering_only_generated_files_shows_them() {
    let runner = showing_fixture(&["src/lib.rs", "tests/fixtures"]);

    let content = diff_paths(&["src/lib.rs", "tests/fixtures"], &runner);

    assert_eq!(content, indoc::indoc! {"
        ```diff
        diff --git a/src/lib.rs b/src/lib.rs
        --- a/src/lib.rs
        +++ b/src/lib.rs
        @@ -1 +1 @@
        -old
        +new
        diff --git a/tests/fixtures/a.snap b/tests/fixtures/a.snap
        --- a/tests/fixtures/a.snap
        +++ b/tests/fixtures/a.snap
        @@ -1 +1 @@
        -1
        +2
        ```"});
}

#[test]
fn only_generated_files_under_a_glob_leaves_only_the_note() {
    // A glob never unfolds anything, so every file it matched is omitted.
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(&[
            "show",
            "--format=",
            "--end-of-options",
            "abc123",
            "--",
            "*.snap",
        ])
        .returns_success("diff --git a/a.snap b/a.snap\n@@ -1 +1 @@\n-1\n+2")
        .expect("git")
        .args(&["check-attr", "--stdin", "-z", "linguist-generated"])
        .returns_success("a.snap\0linguist-generated\0set\0");

    let content = diff_paths(&["*.snap"], &runner);

    assert_eq!(
        content,
        "[Omitted generated files: a.snap (generated, 4 lines). Pass a path covering only \
         generated files to see their diff.]"
    );
}

fn small_diff() -> &'static str {
    "\
diff --git a/src/main.rs b/src/main.rs
index abc..def 100644
--- a/src/main.rs
+++ b/src/main.rs
@@ -1,3 +1,3 @@
 fn main() {
-    println!(\"hello\");
+    println!(\"world\");
 }"
}

fn large_diff(line_count: usize) -> String {
    let mut lines = vec![
        "diff --git a/big.rs b/big.rs".to_string(),
        "--- a/big.rs".to_string(),
        "+++ b/big.rs".to_string(),
        "@@ -1,1000 +1,1000 @@".to_string(),
    ];

    for i in 0..line_count {
        lines.push(format!("+line {i}: some generated content here"));
    }

    lines.join("\n")
}

#[test]
fn option_like_revision_is_passed_as_positional() {
    // `--end-of-options` must precede `<rev>` so an option-shaped value
    // reaches git as a positional rather than as an option to `git show`.
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(&[
            "show",
            "--format=",
            "--end-of-options",
            "--output=/tmp/leak",
            "--",
            "src/main.rs",
        ])
        .returns_success(small_diff())
        .expect("git")
        .args(&["check-attr", "--stdin", "-z", "linguist-generated"])
        .returns_success("");

    let _outcome = git_diff_commit_impl(
        dir.path(),
        "--output=/tmp/leak",
        &["src/main.rs"],
        None,
        None,
        None,
        None,
        &runner,
        &[],
    )
    .unwrap();
}

#[test]
fn basic_diff_commit() {
    let dir = tempdir().unwrap();
    let runner = answering(small_diff());

    let content = git_diff_commit_impl(
        dir.path(),
        "abc123",
        &["src/main.rs"],
        None,
        None,
        None,
        None,
        &runner,
        &[],
    )
    .unwrap()
    .unwrap_content();

    assert!(content.starts_with("```diff\n"));
    assert!(content.ends_with("\n```"));
    assert!(content.contains("println"));
}

#[test]
fn diff_commit_with_pattern() {
    let dir = tempdir().unwrap();
    let runner = answering(small_diff());

    let content = git_diff_commit_impl(
        dir.path(),
        "abc123",
        &["src/main.rs"],
        Some("world"),
        Some(1),
        None,
        None,
        &runner,
        &[],
    )
    .unwrap()
    .unwrap_content();

    assert!(content.contains("```diff\n"));
    assert!(content.contains("world"));
    // The closing diff fence is followed by the `[Showing ...]` note,
    // so we check that both the fence and the note are present rather
    // than that the output ends with the fence.
    assert!(content.contains("\n```\n"), "got: {content}");
    assert!(content.contains("[Showing"), "got: {content}");
}

#[test]
fn diff_commit_empty_diff() {
    let dir = tempdir().unwrap();
    let runner = answering("");

    let content = git_diff_commit_impl(
        dir.path(),
        "abc123",
        &["nonexistent.rs"],
        None,
        None,
        None,
        None,
        &runner,
        &[],
    )
    .unwrap()
    .unwrap_content();

    assert_eq!(
        content,
        "No diff found for the specified revision and paths."
    );
}

#[test]
fn diff_commit_truncates_large_output() {
    let dir = tempdir().unwrap();
    let runner = answering(large_diff(600));

    let content = git_diff_commit_impl(
        dir.path(),
        "abc123",
        &["big.rs"],
        None,
        None,
        None,
        None,
        &runner,
        &[],
    )
    .unwrap()
    .unwrap_content();

    assert!(content.contains("[Showing 500/604 lines."));
    assert!(content.contains("`pattern`"));
    assert!(content.contains("`start_line`"));
}

#[test]
fn diff_commit_range_bypasses_cap() {
    let dir = tempdir().unwrap();
    let runner = answering(large_diff(600));

    let content = git_diff_commit_impl(
        dir.path(),
        "abc123",
        &["big.rs"],
        None,
        None,
        Some(400),
        Some(600),
        &runner,
        &[],
    )
    .unwrap()
    .unwrap_content();

    assert!(content.contains("... (starting from line #400) ..."));
    assert!(content.contains("... (truncated after line #600) ..."));
    assert!(!content.contains("[Showing"));
    // Lines past the 500-line cap must be present.
    assert!(content.contains("line 500:"));
    assert!(content.contains("line 595:"));
}

#[test]
fn diff_commit_range_with_pattern() {
    let dir = tempdir().unwrap();
    let runner = answering(large_diff(600));

    let content = git_diff_commit_impl(
        dir.path(),
        "abc123",
        &["big.rs"],
        Some(r"line 59\d:"),
        Some(0),
        Some(550),
        Some(604),
        &runner,
        &[],
    )
    .unwrap()
    .unwrap_content();

    assert!(content.contains("line 595:"));
    assert!(content.contains("line 599:"));
    assert!(content.contains("... (starting from line #550) ..."));
    assert!(content.contains("[Showing"));

    // Synthesized hunk header carries correct original-file line numbers,
    // seeded by `@@ -1,1000 +1,1000 @@` at line 4 — even though that line
    // sits outside the [550, 604] window. See the matching test in
    // `diff_file_tests.rs` for the full layout walkthrough.
    assert!(
        content.contains("@@ -1,0 +591,10 @@"),
        "expected accurate synthesized hunk header. content:\n{content}"
    );
}

#[test]
fn diff_commit_range_start_beyond_total_errors() {
    let dir = tempdir().unwrap();
    let runner = answering(large_diff(10));

    let outcome = git_diff_commit_impl(
        dir.path(),
        "abc123",
        &["big.rs"],
        None,
        None,
        Some(999),
        None,
        &runner,
        &[],
    )
    .unwrap();

    assert!(outcome.into_content().is_none(), "expected error outcome");
}

#[test]
fn diff_commit_git_error() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::error("fatal: bad revision");

    let outcome = git_diff_commit_impl(
        dir.path(),
        "bad",
        &["file.rs"],
        None,
        None,
        None,
        None,
        &runner,
        &[],
    )
    .unwrap();
    assert!(outcome.into_content().is_none(), "expected error outcome");
}
