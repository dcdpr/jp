use camino_tempfile::tempdir;
use jp_process::{ExitCode, MockProcessRunner, ProcessOutput};

use super::*;

/// A runner answering the diff command with `diff`, and `git check-attr` with
/// no generated files.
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

#[test]
fn generated_files_under_a_mixed_path_are_omitted_with_a_note() {
    let dir = tempdir().unwrap();
    let diff = concat!(
        "diff --git a/src/lib.rs b/src/lib.rs\n",
        "@@ -1 +1 @@\n",
        "-old\n",
        "+new\n",
        "diff --git a/fixtures/a.snap b/fixtures/a.snap\n",
        "@@ -1 +1 @@\n",
        "-1\n",
        "+2\n",
        "diff --git a/fixtures/b.snap b/fixtures/b.snap\n",
        "@@ -1 +1 @@\n",
        "-3\n",
        "+4",
    );
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(&["diff-files", "-p", "--", "."])
        .returns_success(diff)
        .expect("git")
        .args(&["check-attr", "--stdin", "-z", "linguist-generated"])
        .returns_success(concat!(
            "src/lib.rs\0linguist-generated\0unspecified\0",
            "fixtures/a.snap\0linguist-generated\0set\0",
            "fixtures/b.snap\0linguist-generated\0set\0",
        ));

    let content = git_diff_file_impl(
        dir.path(),
        DiffStatus::Unstaged,
        &["."],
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
        concat!(
            "```diff\n",
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "@@ -1 +1 @@\n",
            "-old\n",
            "+new\n",
            "```\n",
            "\n",
            "[Omitted generated files: fixtures/ (generated, 2 files, 8 lines). Pass a path \
             covering only generated files to see their diff.]\n",
            "\n",
        )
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
fn unstaged_basic() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(&["diff-files", "-p", "--", "src/main.rs"])
        .returns_success(small_diff())
        .expect("git")
        .args(&["check-attr", "--stdin", "-z", "linguist-generated"])
        .returns_success("");

    let content = git_diff_file_impl(
        dir.path(),
        DiffStatus::Unstaged,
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
fn staged_basic() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(&[
            "diff-index",
            "--cached",
            "--ita-invisible-in-index",
            "-p",
            "HEAD",
            "--",
            "src/main.rs",
        ])
        .returns_success(small_diff())
        .expect("git")
        .args(&["check-attr", "--stdin", "-z", "linguist-generated"])
        .returns_success("");

    let content = git_diff_file_impl(
        dir.path(),
        DiffStatus::Staged,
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

    assert!(content.contains("println"));
}

#[test]
fn truncates_large_output() {
    let dir = tempdir().unwrap();
    let runner = answering(large_diff(600));

    let content = git_diff_file_impl(
        dir.path(),
        DiffStatus::Unstaged,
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
    // Truncation note now mentions both escape hatches.
    assert!(content.contains("`pattern`"));
    assert!(content.contains("`start_line`"));
}

#[test]
fn pattern_filters_large_output() {
    let dir = tempdir().unwrap();
    let runner = answering(large_diff(600));

    let content = git_diff_file_impl(
        dir.path(),
        DiffStatus::Unstaged,
        &["big.rs"],
        Some("line 42:"),
        Some(0),
        None,
        None,
        &runner,
        &[],
    )
    .unwrap()
    .unwrap_content();

    assert!(content.contains("line 42:"));
    // Pattern mode emits the matches-note, not the truncation note.
    assert!(content.contains("[Showing"));
    assert!(!content.contains("Use `pattern` to search"));
}

#[test]
fn range_bypasses_truncation_cap() {
    let dir = tempdir().unwrap();
    // 600 content lines + 4 header lines = 604 total. Cap is 500.
    let runner = answering(large_diff(600));

    // Ask for a window that extends past the 500-line cap.
    let content = git_diff_file_impl(
        dir.path(),
        DiffStatus::Unstaged,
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

    // Range markers present, no truncation note.
    assert!(content.contains("... (starting from line #400) ..."));
    assert!(content.contains("... (truncated after line #600) ..."));
    assert!(!content.contains("[Showing"));
    // Lines past the 500-line cap must be present.
    assert!(content.contains("line 500:"));
    assert!(content.contains("line 595:"));
}

#[test]
fn range_only_start_line() {
    let dir = tempdir().unwrap();
    let runner = answering(large_diff(600));

    let content = git_diff_file_impl(
        dir.path(),
        DiffStatus::Unstaged,
        &["big.rs"],
        None,
        None,
        Some(550),
        None,
        &runner,
        &[],
    )
    .unwrap()
    .unwrap_content();

    assert!(content.contains("... (starting from line #550) ..."));
    assert!(!content.contains("... (truncated after"));
    // From line 550 of output (4 header lines + content lines), we're at
    // diff content line ~546. Should have lines past 500.
    assert!(content.contains("line 595:"));
}

#[test]
fn range_with_pattern_filters_within_window() {
    let dir = tempdir().unwrap();
    let runner = answering(large_diff(600));

    // `large_diff(600)` layout (1-based):
    //   1  diff --git a/big.rs b/big.rs
    //   2  --- a/big.rs
    //   3  +++ b/big.rs
    //   4  @@ -1,1000 +1,1000 @@
    //   5  +line 0: …
    //   …
    //   604 +line 599: …
    //
    // Window [550, 604] (1-based, inclusive) starts at "+line 545:" and
    // ends at "+line 599:". Pattern `line 59\d:` therefore only matches
    // "line 590:" through "line 599:".
    let content = git_diff_file_impl(
        dir.path(),
        DiffStatus::Unstaged,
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

    // Matches inside the window are present.
    assert!(content.contains("line 595:"));
    assert!(content.contains("line 599:"));
    // Slice markers wrap the grep output.
    assert!(content.contains("... (starting from line #550) ..."));
    assert!(content.contains("... (truncated after line #604) ..."));
    // Grep's matches note is present.
    assert!(content.contains("[Showing"));

    // Synthesized hunk header carries the correct *original-file* line
    // numbers. The seeding `@@ -1,1000 +1,1000 @@` at line 4 sits *outside*
    // the window, but `grep_diff` walked the full diff so its line counters
    // reached new_line=591 by the time it hit the first match ("+line 590:"
    // at original line 595). 10 contiguous matches → new_count=10.
    assert!(
        content.contains("@@ -1,0 +591,10 @@"),
        "expected accurate synthesized hunk header. content:\n{content}"
    );
}

#[test]
fn range_start_beyond_total_errors() {
    let dir = tempdir().unwrap();
    let runner = answering(large_diff(10));

    // Diff has only 14 lines (4 header + 10 content); start_line=999 is past
    // the end.
    let outcome = git_diff_file_impl(
        dir.path(),
        DiffStatus::Unstaged,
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
fn empty_diff() {
    let dir = tempdir().unwrap();
    let runner = answering("");

    let content = git_diff_file_impl(
        dir.path(),
        DiffStatus::Unstaged,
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

    assert_eq!(content, "No changes for the specified paths.");
}

#[test]
fn git_error() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::error("fatal: not a git repository");

    let outcome = git_diff_file_impl(
        dir.path(),
        DiffStatus::Unstaged,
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
