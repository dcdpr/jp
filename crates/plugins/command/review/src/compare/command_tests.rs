use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt as _, symlink};

use camino_tempfile::Utf8TempDir;
use pretty_assertions::assert_eq;

use super::*;
use crate::{
    options::Options,
    tests::test_support::{commit, git, git_options, repository},
};

fn shipped() -> Options {
    Options::read(&git_options()).unwrap()
}

fn shipped_commands(name: &str) -> Commands {
    let options = shipped();
    let (name, comparison) = options.comparison(Some(name)).unwrap();

    Commands::new(&name, comparison, &BTreeMap::new()).unwrap()
}

fn commands(name: &str, diff: &[&str]) -> Commands {
    let comparison = Comparison {
        diff: diff.iter().map(|word| (*word).to_owned()).collect(),
        ..Comparison::default()
    };

    Commands::new(name, &comparison, &BTreeMap::new()).unwrap()
}

fn text(content: &str) -> Side {
    Side::Text(content.to_owned())
}

fn change(path: &str, before: Side, after: Side) -> Change {
    Change {
        path: path.to_owned(),
        renamed_from: None,
        before,
        after,
    }
}

const LETTERS: &str = "a\nb\nc\nd\ne\nf\ng\nh\n";

/// Exercise the shipped `branch` comparison against all change kinds: edited,
/// added, deleted, renamed (with and without edits), empty, binary, git-quoted
/// non-ASCII paths, uncommitted edits, and untracked files.
#[test]
fn the_branch_comparison_reads_every_kind_of_change_git_prints() {
    let root = repository();
    let dir = root.path();
    fs::write(dir.join("edit.txt"), "one\ntwo\nthree\n").unwrap();
    fs::write(dir.join("gone.txt"), "gone\n").unwrap();
    fs::write(dir.join("old name.txt"), LETTERS).unwrap();
    fs::write(dir.join("moved.txt"), "moved\n").unwrap();
    fs::write(dir.join("logo.bin"), [0, 1, 2, 0xff]).unwrap();
    fs::write(dir.join("keep.txt"), "keep\n").unwrap();
    fs::write(dir.join("same.txt"), "same\n").unwrap();
    commit(dir);
    let logo = git(dir, &["rev-parse", "main:logo.bin"]);

    git(dir, &["checkout", "--quiet", "-b", "topic"]);
    fs::write(dir.join("edit.txt"), "one\nTWO\nthree\n").unwrap();
    fs::remove_file(dir.join("gone.txt")).unwrap();
    fs::remove_file(dir.join("old name.txt")).unwrap();
    fs::write(dir.join("new name.txt"), LETTERS.replace("b\n", "B\n")).unwrap();
    fs::create_dir(dir.join("dir")).unwrap();
    fs::rename(dir.join("moved.txt"), dir.join("dir/moved.txt")).unwrap();
    fs::write(dir.join("added.txt"), "added\n").unwrap();
    fs::write(dir.join("empty-new"), "").unwrap();
    fs::write(dir.join("logo.bin"), [0, 1, 2, 0xfe]).unwrap();
    fs::write(dir.join("café.txt"), "coffee\n").unwrap();
    commit(dir);
    fs::write(dir.join("keep.txt"), "kept\n").unwrap();
    fs::write(dir.join("untracked.txt"), "new\n").unwrap();

    let changes = shipped_commands("branch").changes(dir, None).unwrap();

    assert_eq!(changes, vec![
        change("added.txt", Side::Absent, text("added\n")),
        change("café.txt", Side::Absent, text("coffee\n")),
        Change {
            renamed_from: Some("moved.txt".to_owned()),
            ..change("dir/moved.txt", text("moved\n"), text("moved\n"))
        },
        change(
            "edit.txt",
            text("one\ntwo\nthree\n"),
            text("one\nTWO\nthree\n")
        ),
        change("empty-new", Side::Absent, text("")),
        change("gone.txt", text("gone\n"), Side::Absent),
        change("keep.txt", text("keep\n"), text("kept\n")),
        change(
            "logo.bin",
            Side::Binary(logo),
            Side::Binary(store::hash_bytes(&[0, 1, 2, 0xfe]))
        ),
        Change {
            renamed_from: Some("old name.txt".to_owned()),
            ..change(
                "new name.txt",
                text(LETTERS),
                text(&LETTERS.replace("b\n", "B\n"))
            )
        },
        change("untracked.txt", Side::Absent, text("new\n")),
    ]);
}

/// Exercise the shipped `uncommitted` comparison, including a deleted empty
/// file and an untracked file with a git-quoted non-ASCII path.
#[test]
fn the_uncommitted_comparison_reads_what_is_not_committed() {
    let root = repository();
    let dir = root.path();
    fs::write(dir.join("edit.txt"), "one\n").unwrap();
    fs::write(dir.join("empty-gone"), "").unwrap();
    fs::write(dir.join("same.txt"), "same\n").unwrap();
    commit(dir);
    fs::write(dir.join("edit.txt"), "ONE").unwrap();
    fs::remove_file(dir.join("empty-gone")).unwrap();
    fs::write(dir.join("naïve new.txt"), "new\n").unwrap();

    let changes = shipped_commands("uncommitted").changes(dir, None).unwrap();

    assert_eq!(changes, vec![
        change("edit.txt", text("one\n"), text("ONE")),
        change("empty-gone", text(""), Side::Absent),
        change("naïve new.txt", Side::Absent, text("new\n")),
    ]);
}

/// Covers a tracked store file that the diff lists and an untracked store file
/// that `new_files` lists.
///
/// On Unix the untracked file is unreadable, so the comparison fails if it
/// reads the file before omitting it.
/// Windows refuses to read a locked `.lock` file the same way.
#[test]
fn files_in_excluded_directory_are_omitted() {
    let root = repository();
    let dir = root.path();
    fs::create_dir_all(dir.join(".jp/reviews/1h4k2m9")).unwrap();
    fs::write(dir.join(".jp/reviews/1h4k2m9/review.json"), "{}\n").unwrap();
    fs::write(dir.join("a.txt"), "one\n").unwrap();
    commit(dir);
    fs::write(dir.join(".jp/reviews/1h4k2m9/review.json"), "{ }\n").unwrap();
    fs::write(dir.join(".jp/reviews/1h4k2m9/.lock"), "").unwrap();
    #[cfg(unix)]
    fs::set_permissions(
        dir.join(".jp/reviews/1h4k2m9/.lock"),
        fs::Permissions::from_mode(0o000),
    )
    .unwrap();
    fs::write(dir.join("a.txt"), "ONE\n").unwrap();
    fs::write(dir.join("new.txt"), "new\n").unwrap();

    let changes = shipped_commands("uncommitted")
        .changes(dir, Some(Utf8Path::new(".jp/reviews")))
        .unwrap();

    assert_eq!(changes, vec![
        change("a.txt", text("one\n"), text("ONE\n")),
        change("new.txt", Side::Absent, text("new\n")),
    ]);
}

#[test]
fn a_comparison_that_finds_nothing_changes_no_file() {
    let root = repository();
    fs::write(root.path().join("same.txt"), "same\n").unwrap();
    commit(root.path());

    assert_eq!(
        shipped_commands("uncommitted").changes(root.path(), None),
        Ok(vec![])
    );
}

/// With `core.autocrlf`, git emits `\n` for a CRLF working-tree file.
/// Converting the base side to match disk line endings keeps only edited lines
/// changed.
#[test]
fn the_base_side_takes_the_line_endings_the_file_has_on_disk() {
    let root = repository();
    let dir = root.path();
    git(dir, &["config", "core.autocrlf", "true"]);
    fs::write(dir.join("dos.txt"), "one\r\ntwo\r\n").unwrap();
    commit(dir);
    fs::write(dir.join("dos.txt"), "one\r\nTWO\r\n").unwrap();

    let changes = shipped_commands("uncommitted").changes(dir, None).unwrap();

    assert_eq!(changes, vec![change(
        "dos.txt",
        text("one\r\ntwo\r\n"),
        text("one\r\nTWO\r\n")
    )]);
}

#[cfg(unix)]
#[test]
fn a_change_of_mode_alone_holds_the_file_on_both_sides() {
    let root = repository();
    let dir = root.path();
    fs::write(dir.join("run.sh"), "echo\n").unwrap();
    commit(dir);
    fs::set_permissions(dir.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();

    let changes = shipped_commands("uncommitted").changes(dir, None).unwrap();

    assert_eq!(changes, vec![change(
        "run.sh",
        text("echo\n"),
        text("echo\n")
    )]);
}

/// A symbolic link stores its target path in the diff rather than reading
/// through to the target file.
#[cfg(unix)]
#[test]
fn a_symbolic_link_is_read_as_git_prints_it() {
    let root = repository();
    let dir = root.path();
    fs::write(dir.join("target.txt"), "target\n").unwrap();
    commit(dir);
    symlink("target.txt", dir.join("link")).unwrap();
    git(dir, &["add", "--all"]);

    let changes = shipped_commands("uncommitted").changes(dir, None).unwrap();

    assert_eq!(changes, vec![change(
        "link",
        Side::Absent,
        text("target.txt")
    )]);
}

/// Untracked symbolic links from `git ls-files --others` record their target
/// path without reading targets outside the workspace.
#[cfg(unix)]
#[test]
fn an_untracked_symbolic_link_is_recorded_as_the_path_it_points_to() {
    let outside = Utf8TempDir::new().unwrap();
    fs::write(outside.path().join("secret.txt"), "secret\n").unwrap();
    let root = repository();
    let dir = root.path();
    fs::write(dir.join("a.txt"), "one\n").unwrap();
    commit(dir);
    symlink(outside.path().join("secret.txt"), dir.join("link")).unwrap();
    symlink(outside.path(), dir.join("linked-dir")).unwrap();

    let changes = shipped_commands("uncommitted").changes(dir, None).unwrap();

    assert_eq!(changes, vec![
        change(
            "link",
            Side::Absent,
            text(outside.path().join("secret.txt").as_str())
        ),
        change("linked-dir", Side::Absent, text(outside.path().as_str())),
    ]);
}

/// Git reports the file as deleted, and the files in the directory under their
/// own paths.
#[test]
fn a_file_replaced_by_a_directory_is_deleted() {
    let root = repository();
    let dir = root.path();
    fs::write(dir.join("thing"), "file\n").unwrap();
    commit(dir);
    fs::remove_file(dir.join("thing")).unwrap();
    fs::create_dir(dir.join("thing")).unwrap();
    fs::write(dir.join("thing/inner.txt"), "inner\n").unwrap();

    let changes = shipped_commands("uncommitted").changes(dir, None).unwrap();

    assert_eq!(changes, vec![
        change("thing", text("file\n"), Side::Absent),
        change("thing/inner.txt", Side::Absent, text("inner\n")),
    ]);
}

#[test]
fn a_directory_replaced_by_a_file_deletes_the_files_in_it() {
    let root = repository();
    let dir = root.path();
    fs::create_dir(dir.join("thing")).unwrap();
    fs::write(dir.join("thing/inner.txt"), "inner\n").unwrap();
    commit(dir);
    fs::remove_dir_all(dir.join("thing")).unwrap();
    fs::write(dir.join("thing"), "file\n").unwrap();

    let changes = shipped_commands("uncommitted").changes(dir, None).unwrap();

    assert_eq!(changes, vec![
        change("thing", Side::Absent, text("file\n")),
        change("thing/inner.txt", text("inner\n"), Side::Absent),
    ]);
}

#[test]
fn each_placeholder_takes_its_argument_and_a_default_fills_the_rest() {
    let comparison = Comparison {
        diff: vec![
            "git".to_owned(),
            "diff".to_owned(),
            "{base}...{head}".to_owned(),
            "@{upstream}".to_owned(),
        ],
        new_files: Some(vec!["list".to_owned(), "{head}".to_owned()]),
        args: BTreeMap::from([
            ("base".to_owned(), "main".to_owned()),
            ("head".to_owned(), "HEAD".to_owned()),
        ]),
        ..Comparison::default()
    };
    let given = BTreeMap::from([("base".to_owned(), "develop".to_owned())]);

    assert_eq!(
        Commands::new("branch", &comparison, &given),
        Ok(Commands {
            name: "branch".to_owned(),
            diff: vec![
                "git".to_owned(),
                "diff".to_owned(),
                "develop...HEAD".to_owned(),
                "@{upstream}".to_owned(),
            ],
            new_files: Some(vec!["list".to_owned(), "HEAD".to_owned()]),
        })
    );
}

/// Reject empty, unknown, and flag-like argument values so callers (including
/// an assistant) cannot inject flags such as `--output=FILE` into git.
#[test]
fn rejects_empty_unknown_and_flag_like_arguments() {
    let comparison = Comparison {
        diff: vec!["git".to_owned(), "diff".to_owned(), "{base}".to_owned()],
        args: BTreeMap::from([("base".to_owned(), "main".to_owned())]),
        ..Comparison::default()
    };
    let new = |name: &str, value: &str| {
        let given = BTreeMap::from([(name.to_owned(), value.to_owned())]);
        Commands::new("branch", &comparison, &given).unwrap_err()
    };

    assert_eq!(
        new("base", "--output=stolen"),
        "Comparison `branch` cannot run: argument `base` cannot start with `-` \
         (`--output=stolen`), as the command would parse it as a flag."
    );
    assert_eq!(
        new("base", ""),
        "Comparison `branch` cannot run: argument `base` cannot be empty."
    );
    assert_eq!(
        new("head", "HEAD"),
        "Comparison `branch` cannot run: unknown argument `head` (valid arguments: `base`)."
    );
}

/// The shipped commands place `--end-of-options` before substituted arguments
/// so git treats values as revisions rather than flags such as `--output`.
#[test]
fn end_of_options_prevents_flag_injection_in_git_commands() {
    let root = repository();
    let dir = root.path();
    fs::write(dir.join("a.txt"), "one\n").unwrap();
    commit(dir);
    fs::write(dir.join("a.txt"), "ONE\n").unwrap();
    let shipped = shipped_commands("branch");
    let unchecked = Commands {
        diff: shipped
            .diff
            .iter()
            .map(|word| word.replace("main", "--output=stolen"))
            .collect(),
        ..shipped
    };
    assert!(unchecked.diff.contains(&"--output=stolen".to_owned()));

    let error = unchecked.changes(dir, None).unwrap_err();

    assert!(error.contains("--output=stolen"), "{error}");
    assert!(!dir.join("stolen").exists());
}

#[test]
fn a_diff_that_prints_a_file_in_part_names_the_flag_that_prints_it_whole() {
    let root = repository();
    let dir = root.path();
    fs::write(dir.join("long.txt"), LETTERS).unwrap();
    commit(dir);
    fs::write(dir.join("long.txt"), LETTERS.replace("g\n", "G\n")).unwrap();
    let short = commands("short", &["git", "diff", "HEAD", "--unified=1"]);

    assert_eq!(
        short.changes(dir, None).unwrap_err(),
        "The `diff` command for comparison `short` produced a partial diff for `long.txt`. It \
         must include full file context: pass `--unified=1000000`."
    );
}

#[test]
fn a_diff_command_that_fails_says_what_it_printed() {
    let root = repository();
    fs::write(root.path().join("a.txt"), "one\n").unwrap();
    commit(root.path());
    let bad = commands("bad", &["git", "diff", "no-such-revision", "--"]);

    let error = bad.changes(root.path(), None).unwrap_err();

    // Exit status formatting and git stderr vary by platform and git version.
    assert!(
        error.starts_with(
            "The `diff` command `git diff no-such-revision --` for comparison `bad` failed ("
        ),
        "{error}"
    );
    assert!(error.contains("no-such-revision"), "{error}");
}

#[test]
fn a_program_that_cannot_run_is_an_error() {
    let root = Utf8TempDir::new().unwrap();
    let missing = commands("missing", &["jp-review-test-no-such-program"]);

    let error = missing.changes(root.path(), None).unwrap_err();

    assert!(
        error.starts_with(
            "Failed to run `diff` command `jp-review-test-no-such-program` for comparison \
             `missing`: "
        ),
        "{error}"
    );
}

#[cfg(unix)]
fn diff_of_a(after: &str) -> String {
    format!("--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-one\n+{after}\n")
}

/// Retry the diff command once if a file changed on disk while the first diff
/// was running.
#[cfg(unix)]
#[test]
fn retries_diff_once_on_working_tree_mismatch() {
    let root = Utf8TempDir::new().unwrap();
    let dir = root.path();
    fs::write(dir.join("a.txt"), "ONE\n").unwrap();
    fs::write(dir.join("stale.diff"), diff_of_a("OLD")).unwrap();
    fs::write(dir.join("fresh.diff"), diff_of_a("ONE")).unwrap();
    // Emit the stale diff on the first run and the matching diff afterward.
    let script =
        "echo run >> runs; if [ -e ran ]; then cat fresh.diff; else touch ran; cat stale.diff; fi";
    let twice = commands("twice", &["sh", "-c", script]);

    let changes = twice.changes(dir, None).unwrap();

    assert_eq!(changes, vec![change("a.txt", text("one\n"), text("ONE\n"))]);
    assert_eq!(fs::read_to_string(dir.join("runs")).unwrap(), "run\nrun\n");
}

#[cfg(unix)]
#[test]
fn fails_after_two_consecutive_working_tree_mismatches() {
    let root = Utf8TempDir::new().unwrap();
    let dir = root.path();
    fs::write(dir.join("a.txt"), "ONE\n").unwrap();
    fs::write(dir.join("stale.diff"), diff_of_a("OLD")).unwrap();
    let stale = commands("stale", &["sh", "-c", "echo run >> runs; cat stale.diff"]);

    assert_eq!(
        stale.changes(dir, None).unwrap_err(),
        "The `diff` command for comparison `stale` did not match the working tree content of \
         `a.txt` on two consecutive attempts. This can happen if a clean/smudge filter rewrites \
         the file on checkout or if the file is actively being modified."
    );
    assert_eq!(fs::read_to_string(dir.join("runs")).unwrap(), "run\nrun\n");
}

/// `diff` exits with 1 when files differ, which indicates differences rather
/// than an error.
#[cfg(unix)]
#[test]
fn a_diff_command_that_exits_with_one_found_differences() {
    let root = Utf8TempDir::new().unwrap();
    let dir = root.path();
    fs::write(dir.join("a.txt"), "ONE\n").unwrap();
    fs::write(dir.join("fresh.diff"), diff_of_a("ONE")).unwrap();
    let differs = commands("differs", &["sh", "-c", "cat fresh.diff; exit 1"]);

    assert_eq!(
        differs.changes(dir, None),
        Ok(vec![change("a.txt", text("one\n"), text("ONE\n"))])
    );
}

/// Exit code 1 with no diff output (such as `jj` on an unknown revision) must
/// fail rather than report an empty change set.
#[cfg(unix)]
#[test]
fn exit_status_one_without_a_diff_is_a_failure() {
    let root = Utf8TempDir::new().unwrap();
    let script = "echo 'no such base' >&2; exit 1";
    let failing = commands("failing", &["sh", "-c", script]);

    assert_eq!(
        failing.changes(root.path(), None).unwrap_err(),
        "The `diff` command `sh -c echo 'no such base' >&2; exit 1` for comparison `failing` \
         failed (exit status: 1): no such base"
    );
}

#[test]
fn a_path_outside_the_workspace_is_refused() {
    assert_eq!(
        normalize_relative_path("./src/lib.rs"),
        Ok("src/lib.rs".to_owned())
    );
    assert_eq!(
        normalize_relative_path("../secrets.txt"),
        Err("Comparison path is outside the workspace: `../secrets.txt`".to_owned())
    );
    assert_eq!(
        normalize_relative_path("/etc/passwd"),
        Err("Comparison path is outside the workspace: `/etc/passwd`".to_owned())
    );
    assert_eq!(
        normalize_relative_path("."),
        Err("Comparison path is not a file: `.`".to_owned())
    );
}

#[test]
fn lines_compare_without_their_line_endings() {
    assert!(same_lines(b"one\ntwo\n", b"one\r\ntwo\r\n"));
    assert!(!same_lines(b"one\ntwo\n", b"one\r\ntwo"));
    assert!(!same_lines(b"one\n", b"one\r"));
    assert_eq!(
        match_line_endings(b"a\nb".to_vec(), b"x\n", b"x\r\n"),
        b"a\r\nb"
    );
    assert_eq!(
        match_line_endings(b"a\r\nb\r\n".to_vec(), b"x\r\n", b"x\n"),
        b"a\nb\n"
    );
    assert_eq!(
        match_line_endings(b"a\r\nb\n".to_vec(), b"x\n", b"x\n"),
        b"a\r\nb\n"
    );
}
