use camino_tempfile::tempdir;
use jp_process::MockProcessRunner;

use super::*;

fn single_file_diff() -> &'static str {
    "\
diff --git a/test.rs b/test.rs
index abc123..def456 100644
--- a/test.rs
+++ b/test.rs
@@ -1 +1 @@
-old line
+new line"
}

fn two_file_diff() -> &'static str {
    "\
diff --git a/src/main.rs b/src/main.rs
--- a/src/main.rs
+++ b/src/main.rs
@@ -1,3 +1,3 @@
 fn main() {
-    println!(\"hello\");
+    println!(\"world\");
 }
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1 +1 @@
-pub fn greet() {}
+pub fn greet(name: &str) {}"
}

/// Build a single-file diff with `line_count` added lines.
fn large_file_diff(line_count: usize) -> String {
    let mut lines = vec![
        "diff --git a/big.rs b/big.rs".to_string(),
        "--- a/big.rs".to_string(),
        "+++ b/big.rs".to_string(),
        "@@ -1,1000 +1,1000 @@".to_string(),
    ];

    for i in 0..line_count {
        lines.push(format!("+line {i}: generated content"));
    }

    lines.join("\n")
}

#[test]
fn parse_status_valid() {
    assert_eq!(DiffStatus::parse("staged").unwrap(), DiffStatus::Staged);
    assert_eq!(DiffStatus::parse("unstaged").unwrap(), DiffStatus::Unstaged);
}

#[test]
fn parse_status_rejects_all() {
    let err = DiffStatus::parse("all").unwrap_err();
    assert!(err.contains("all"), "error should mention the bad value");
}

#[test]
fn parse_status_invalid() {
    let err = DiffStatus::parse("bogus").unwrap_err();
    assert!(err.contains("bogus"), "error should mention the bad value");
}

#[test]
fn extract_path_normal() {
    assert_eq!(
        extract_path("diff --git a/src/main.rs b/src/main.rs"),
        "src/main.rs"
    );
}

#[test]
fn extract_path_no_b_prefix() {
    assert_eq!(extract_path("garbage"), "garbage");
}

#[test]
fn extract_source_of_a_rename() {
    assert_eq!(
        extract_source("diff --git a/testdata/x.yml b/fixtures/x.yml").as_deref(),
        Some("testdata/x.yml")
    );
    assert_eq!(extract_source("diff --git a/src/lib.rs b/src/lib.rs"), None);
}

#[test]
fn split_single_file() {
    let files = split_into_files(single_file_diff());
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "test.rs");
    assert_eq!(files[0].line_count, 7);
}

#[test]
fn split_two_files() {
    let files = split_into_files(two_file_diff());
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].path, "src/main.rs");
    assert_eq!(files[1].path, "src/lib.rs");
}

#[test]
fn combined_sections_and_unmerged_notes_are_sections_of_their_own() {
    let diff = concat!(
        "diff --cc src/lib.rs\n",
        "@@@ -1,1 -1,1 +1,5 @@@\n",
        "++<<<<<<< HEAD\n",
        "diff --git a/fixtures/a.snap b/fixtures/a.snap\n",
        "@@ -1 +1 @@\n",
        "-1\n",
        "+2\n",
        "* Unmerged path src/main.rs",
    );

    let files = split_into_files(diff);

    let sections: Vec<(&str, bool, usize)> = files
        .iter()
        .map(|file| (file.path.as_str(), file.foldable, file.line_count))
        .collect();
    assert_eq!(sections, [
        ("src/lib.rs", false, 3),
        ("fixtures/a.snap", true, 4),
        ("src/main.rs", false, 1),
    ]);
}

#[test]
fn text_before_any_header_is_a_section_of_its_own() {
    let files = split_into_files("stray\ndiff --git a/a.rs b/a.rs\n+x");

    let sections: Vec<(&str, bool, &str)> = files
        .iter()
        .map(|file| (file.path.as_str(), file.foldable, file.text.as_str()))
        .collect();
    assert_eq!(sections, [
        ("", false, "stray"),
        ("a.rs", true, "diff --git a/a.rs b/a.rs\n+x"),
    ]);
}

#[test]
fn a_generated_file_in_conflict_is_not_folded() {
    let diff = concat!(
        "diff --cc fixtures/a.snap\n",
        "@@@ -1,1 -1,1 +1,5 @@@\n",
        "diff --git a/fixtures/b.snap b/fixtures/b.snap\n",
        "@@ -1 +1 @@\n",
        "-1\n",
        "+2",
    );
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(&["diff-files", "-p", "--"])
        .returns_success(diff)
        .expect("git")
        .args(CHECK_ATTR)
        .returns_success(concat!(
            "fixtures/a.snap\0linguist-generated\0set\0",
            "fixtures/b.snap\0linguist-generated\0set\0",
        ));

    let content = unstaged(&[], &runner);

    let summary = content.split("\n\n").next().unwrap();
    assert_eq!(summary, indoc::indoc! {"
        Changed files:
          fixtures/a.snap (2 lines)
          fixtures/b.snap (generated, 4 lines)"});
}

#[test]
fn split_empty_diff() {
    let files = split_into_files("");
    assert!(files.is_empty());
}

const CHECK_ATTR: &[&str] = &["check-attr", "--stdin", "-z", "linguist-generated"];

/// Format `diff` with no generated files.
fn format(diff: &str, max_lines_per_file: usize) -> String {
    format_diff(&split_into_files(diff), &HashSet::new(), max_lines_per_file)
}

/// A diff of a source file and two fixtures, the fixtures generated.
fn diff_with_fixtures() -> &'static str {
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
+2
diff --git a/tests/fixtures/b.snap b/tests/fixtures/b.snap
--- a/tests/fixtures/b.snap
+++ b/tests/fixtures/b.snap
@@ -1 +1,2 @@
-3
+4
+5"
}

/// A runner answering `git diff-files` with [`diff_with_fixtures`], and `git
/// check-attr` with its fixtures marked generated.
fn diffing_fixtures(paths: &[&str]) -> MockProcessRunner {
    let mut args = vec!["diff-files", "-p", "--"];
    args.extend(paths);

    MockProcessRunner::builder()
        .expect("git")
        .args(&args)
        .returns_success(diff_with_fixtures())
        .expect("git")
        .args(CHECK_ATTR)
        .returns_success(concat!(
            "src/lib.rs\0linguist-generated\0unspecified\0",
            "tests/fixtures/a.snap\0linguist-generated\0set\0",
            "tests/fixtures/b.snap\0linguist-generated\0set\0",
        ))
}

fn unstaged(paths: &[&str], runner: &MockProcessRunner) -> String {
    let dir = tempdir().unwrap();
    let paths: Vec<String> = paths.iter().map(|path| (*path).to_owned()).collect();

    git_diff_impl(dir.path(), &paths, DiffStatus::Unstaged, runner, &[])
        .unwrap()
        .unwrap_content()
}

#[test]
fn generated_files_are_folded_and_their_diffs_omitted() {
    let runner = diffing_fixtures(&[]);

    let content = unstaged(&[], &runner);

    assert_eq!(content, indoc::indoc! {"
        Changed files:
          src/lib.rs (6 lines)
          tests/fixtures/ (generated, 2 files, 13 lines)

        ```diff
        diff --git a/src/lib.rs b/src/lib.rs
        --- a/src/lib.rs
        +++ b/src/lib.rs
        @@ -1 +1 @@
        -old
        +new
        ```"});
}

#[test]
fn a_requested_directory_of_generated_files_is_diffed() {
    let runner = diffing_fixtures(&["src/lib.rs", "tests/fixtures"]);

    let content = unstaged(&["src/lib.rs", "tests/fixtures"], &runner);

    assert_eq!(content, indoc::indoc! {"
        Changed files:
          src/lib.rs (6 lines)
          tests/fixtures/a.snap (6 lines)
          tests/fixtures/b.snap (7 lines)

        ```diff
        diff --git a/src/lib.rs b/src/lib.rs
        --- a/src/lib.rs
        +++ b/src/lib.rs
        @@ -1 +1 @@
        -old
        +new
        ```
        ```diff
        diff --git a/tests/fixtures/a.snap b/tests/fixtures/a.snap
        --- a/tests/fixtures/a.snap
        +++ b/tests/fixtures/a.snap
        @@ -1 +1 @@
        -1
        +2
        ```
        ```diff
        diff --git a/tests/fixtures/b.snap b/tests/fixtures/b.snap
        --- a/tests/fixtures/b.snap
        +++ b/tests/fixtures/b.snap
        @@ -1 +1,2 @@
        -3
        +4
        +5
        ```"});
}

#[test]
fn a_lone_generated_file_keeps_its_path() {
    let files = split_into_files(diff_with_fixtures());
    let generated: HashSet<String> = ["tests/fixtures/a.snap".to_owned()].into();

    let out = format_diff(&files, &generated, MAX_LINES_PER_FILE);

    let summary = out.split("\n\n").next().unwrap();
    assert_eq!(summary, indoc::indoc! {"
        Changed files:
          src/lib.rs (6 lines)
          tests/fixtures/a.snap (generated, 6 lines)
          tests/fixtures/b.snap (7 lines)"});
}

#[test]
fn a_failing_attribute_lookup_is_reported() {
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(&["diff-files", "-p", "--"])
        .returns_success(single_file_diff())
        .expect("git")
        .args(CHECK_ATTR)
        .returns_error("fatal: bad attribute\n");
    let dir = tempdir().unwrap();

    let outcome = git_diff_impl(dir.path(), &[], DiffStatus::Unstaged, &runner, &[]).unwrap();

    let jp_tool::Outcome::Error { message, .. } = outcome else {
        panic!("expected an error, got {outcome:?}");
    };
    assert_eq!(message, "git check-attr failed: fatal: bad attribute");
}

#[test]
fn format_small_diff_not_truncated() {
    let out = format(single_file_diff(), MAX_LINES_PER_FILE);

    assert!(out.contains("Changed files:"));
    assert!(out.contains("test.rs (7 lines)"));
    assert!(!out.contains("truncated"));
    assert!(out.contains("```diff"));
    assert!(out.contains("-old line"));
    assert!(out.contains("+new line"));
}

#[test]
fn format_multi_file_diff() {
    let out = format(two_file_diff(), MAX_LINES_PER_FILE);

    assert!(out.contains("src/main.rs"));
    assert!(out.contains("src/lib.rs"));
    assert!(out.contains("println"));
    assert!(out.contains("greet"));
}

#[test]
fn format_truncates_large_file() {
    let diff = large_file_diff(100);
    let out = format(&diff, 20);

    assert!(out.contains("truncated to 20"));
    assert!(out.contains("[Truncated 20/104 lines for `big.rs`."));
    assert!(out.contains("git_diff_file"));

    // Should contain exactly 20 lines of diff content inside the code fence
    let fence_content = out
        .split("```diff\n")
        .nth(1)
        .unwrap()
        .split("\n```")
        .next()
        .unwrap();
    assert_eq!(fence_content.lines().count(), 20);
}

#[test]
fn format_shows_trailing_note_when_truncated() {
    let diff = large_file_diff(100);
    let out = format(&diff, 20);

    assert!(out.contains("Some files were truncated."));
}

#[test]
fn format_empty_diff() {
    assert_eq!(format("", 50), "No changes.");
}

/// A runner answering the diff command `args` with [`single_file_diff`], and
/// `git check-attr` with nothing generated.
fn diffing_one_file(args: &[&str]) -> MockProcessRunner {
    MockProcessRunner::builder()
        .expect("git")
        .args(args)
        .returns_success(single_file_diff())
        .expect("git")
        .args(CHECK_ATTR)
        .returns_success("test.rs\0linguist-generated\0unspecified\0")
}

#[test]
fn unstaged_diff() {
    let dir = tempdir().unwrap();
    let runner = diffing_one_file(&["diff-files", "-p", "--", "test.rs"]);

    let content = git_diff_impl(
        dir.path(),
        &["test.rs".to_string()],
        DiffStatus::Unstaged,
        &runner,
        &[],
    )
    .unwrap()
    .unwrap_content();

    assert!(content.contains("Changed files:"));
    assert!(content.contains("test.rs"));
    assert!(content.contains("-old line"));
    assert!(content.contains("+new line"));
}

#[test]
fn staged_diff() {
    let dir = tempdir().unwrap();
    let runner = diffing_one_file(&[
        "diff-index",
        "--cached",
        "--ita-invisible-in-index",
        "-p",
        "HEAD",
        "--",
        "test.rs",
    ]);

    let content = git_diff_impl(
        dir.path(),
        &["test.rs".to_string()],
        DiffStatus::Staged,
        &runner,
        &[],
    )
    .unwrap()
    .unwrap_content();

    assert!(content.contains("test.rs"));
}

#[test]
fn empty_diff_output() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::success("");

    let content = git_diff_impl(dir.path(), &[], DiffStatus::Unstaged, &runner, &[])
        .unwrap()
        .unwrap_content();

    assert_eq!(content, "No changes.");
}
