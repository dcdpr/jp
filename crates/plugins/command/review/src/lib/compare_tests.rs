//! `jp review start --compare`, run against a git repository with the
//! comparisons `jp review init --vcs git` writes.

use pretty_assertions::assert_eq;

use super::{
    test_support::{commit, git, git_options, repository},
    *,
};
use crate::store::hash;

/// Run `args` the way the host does in a workspace configured with git's
/// comparisons.
fn run_compared(root: &Utf8Path, args: &[&str]) -> Ran {
    run_init(init_message(root, args, OutputFormat::Text, git_options()))
}

/// A repository on the branch `topic`, which changed `a.md` since it left
/// `main`; `same.md` is as `main` holds it.
///
/// The store the tests keep reviews in is ignored, as a store in user-local
/// storage is outside the repository.
fn branch() -> Utf8TempDir {
    let root = repository();
    let dir = root.path();
    fs::write(dir.join(".gitignore"), ".user/\n").unwrap();
    fs::write(dir.join("a.md"), "one\ntwo\n").unwrap();
    fs::write(dir.join("same.md"), "same\n").unwrap();
    commit(dir);
    git(dir, &["checkout", "--quiet", "-b", "topic"]);
    fs::write(dir.join("a.md"), "one\nTWO\n").unwrap();
    commit(dir);

    root
}

#[test]
fn a_review_of_a_comparison_starts_with_the_base_and_the_files_that_differ() {
    let root = branch();
    let dir = root.path();
    fs::write(dir.join("new.md"), "new\n").unwrap();

    let ran = run_compared(dir, &["start", "--compare"]);

    assert_eq!((ran.code, ran.reason), (0, None));
    let id = ran.text.split_once(':').unwrap().0.to_owned();
    assert_eq!(
        ran.text,
        format!("{id}: 2 files, version 2 (version 1 is the base)\n")
    );
    let review = stored(dir, &id);
    assert_eq!(review["title"], "Changes on this branch");
    assert_eq!(
        review["comparison"],
        json!({ "name": "branch", "args": { "base": "main" } })
    );
    assert_eq!(review.get("paths"), None);
    assert_eq!(
        review["versions"],
        json!([
            {
                "number": 1,
                "label": "base",
                "created_at": review["created_at"],
                "files": { "a.md": hash("one\ntwo\n"), "new.md": null }
            },
            {
                "number": 2,
                "created_at": review["created_at"],
                "base": 1,
                "files": { "a.md": hash("one\nTWO\n"), "new.md": hash("new\n") }
            }
        ])
    );
}

/// A command that reads the working tree records it first, and the comparison
/// runs again: a file changed since joins the review.
#[test]
fn a_file_changed_after_the_review_started_joins_it() {
    let root = branch();
    let dir = root.path();
    let ran = run_compared(dir, &["start", "--compare", "branch"]);
    let id = ran.text.split_once(':').unwrap().0.to_owned();
    // The first version of the working tree has no earlier one to compare
    // with, so `diff` shows what it changed since the base.
    let since_base = run_compared(dir, &["diff", &id]);
    assert_eq!(
        since_base.text,
        "--- v1/a.md\n+++ v2/a.md\n@@ -1,2 +1,2 @@\n one\n-two\n+TWO\n"
    );
    fs::write(dir.join("same.md"), "SAME\n").unwrap();

    let ran = run_compared(dir, &["comment", &id, "--at", "same.md:1", "Why shout?"]);

    assert_eq!((ran.code, ran.reason), (0, None));
    let review = stored(dir, &id);
    assert_eq!(
        review["versions"][0]["files"],
        json!({ "a.md": hash("one\ntwo\n"), "same.md": hash("same\n") })
    );
    assert_eq!(review["versions"][2]["base"], 1);
    assert_eq!(
        review["versions"][2]["files"],
        json!({ "a.md": hash("one\nTWO\n"), "same.md": hash("SAME\n") })
    );
    assert_eq!(
        review["comments"][0]["anchor"],
        json!({ "version": 3, "path": "same.md", "range": "1" })
    );

    let diff = run_compared(dir, &["diff", &id, "--from", "1"]);
    assert_eq!(
        diff.text,
        "--- v1/a.md\n+++ v3/a.md\n@@ -1,2 +1,2 @@\n one\n-two\n+TWO\n--- v1/same.md\n+++ \
         v3/same.md\n@@ -1 +1 @@\n-same\n+SAME\n"
    );
    // A later version is compared with the working tree before it, not with
    // the base.
    let since_last = run_compared(dir, &["diff", &id]);
    assert_eq!(
        since_last.text,
        "--- v2/same.md\n+++ v3/same.md\n@@ -1 +1 @@\n-same\n+SAME\n"
    );
}

#[test]
fn an_argument_names_another_base() {
    let root = branch();
    let dir = root.path();
    git(dir, &["branch", "other", "topic"]);
    fs::write(dir.join("same.md"), "SAME\n").unwrap();

    let ran = run_compared(dir, &[
        "start",
        "--compare",
        "branch",
        "--arg",
        "base=other",
        "--title",
        "Since other",
    ]);

    assert_eq!((ran.code, ran.reason), (0, None));
    let id = ran.text.split_once(':').unwrap().0.to_owned();
    let review = stored(dir, &id);
    assert_eq!(review["title"], "Since other");
    assert_eq!(
        review["comparison"],
        json!({ "name": "branch", "args": { "base": "other" } })
    );
    assert_eq!(
        review["versions"][1]["files"],
        json!({ "same.md": hash("SAME\n") })
    );
}

#[test]
fn a_comparison_that_cannot_start_says_why() {
    let root = branch();
    let dir = root.path();
    let reason = |args: &[&str]| {
        let ran = run_compared(dir, args);
        ran.reason
            .unwrap_or_else(|| format!("no failure: {}", ran.text))
    };

    assert_eq!(
        reason(&["start", "--compare", "staged"]),
        "No comparison `staged`; the comparisons are `branch`, `uncommitted`."
    );
    assert_eq!(
        reason(&["start", "--compare", "branch", "--arg", "base=--output=x"]),
        "The comparison `branch` can't start: The argument `base` starts with `-`, which the \
         command would read as an option: `--output=x`."
    );
    assert_eq!(
        reason(&["start", "--compare", "uncommitted"]),
        "The comparison `uncommitted` finds no file that differs, so there is nothing to review."
    );
    assert_eq!(
        run_args(dir, &["start", "--compare"]).reason.unwrap(),
        "No comparison is configured; `jp review init DIR --vcs git` writes the ones for git, \
         under `plugins.command.review.options.comparisons`."
    );
    let with_files = reason(&["start", "--arg", "base=main", "a.md"]);
    assert!(
        with_files.contains("'--arg <NAME=VALUE>' cannot be used with '[FILE]...'"),
        "{with_files}"
    );
    let unnamed = reason(&["start", "--compare", "branch", "--arg", "main"]);
    assert!(
        unnamed.contains("it names no argument, as in `base=develop`"),
        "{unnamed}"
    );
}
