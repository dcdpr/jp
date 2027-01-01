#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt as _, symlink};

use camino_tempfile::Utf8TempDir;
use pretty_assertions::assert_eq;

use super::*;
use crate::{
    options::Options,
    tests::test_support::{commit, git, git_options, repository},
};

/// The options `jp review init --vcs git` writes.
fn shipped() -> Options {
    Options::read(&git_options()).unwrap()
}

/// The commands of the shipped comparison `name`, with its default arguments.
fn shipped_commands(name: &str) -> Commands {
    let options = shipped();
    let (name, comparison) = options.comparison(Some(name)).unwrap();

    Commands::new(&name, comparison, &BTreeMap::new()).unwrap()
}

/// The commands of a comparison `name` whose `diff` command is `diff`.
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

/// The shipped `branch` comparison, run by git on a branch with every kind of
/// change it has to read: edited, added, deleted, renamed with and without
/// edits, empty, binary, named with a byte git quotes, uncommitted, and
/// untracked.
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

    let changes = shipped_commands("branch").changes(dir).unwrap();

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

/// The shipped `uncommitted` comparison: what the working tree holds that the
/// last commit doesn't, a deleted empty file and an untracked file whose name
/// git quotes included.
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

    let changes = shipped_commands("uncommitted").changes(dir).unwrap();

    assert_eq!(changes, vec![
        change("edit.txt", text("one\n"), text("ONE")),
        change("empty-gone", text(""), Side::Absent),
        change("naïve new.txt", Side::Absent, text("new\n")),
    ]);
}

#[test]
fn a_comparison_that_finds_nothing_changes_no_file() {
    let root = repository();
    fs::write(root.path().join("same.txt"), "same\n").unwrap();
    commit(root.path());

    assert_eq!(
        shipped_commands("uncommitted").changes(root.path()),
        Ok(vec![])
    );
}

/// With `core.autocrlf`, git prints `\n` for a file that holds `\r\n` on disk.
/// The base side is given the file's line endings, so only the edited line
/// differs.
#[test]
fn the_base_side_takes_the_line_endings_the_file_has_on_disk() {
    let root = repository();
    let dir = root.path();
    git(dir, &["config", "core.autocrlf", "true"]);
    fs::write(dir.join("dos.txt"), "one\r\ntwo\r\n").unwrap();
    commit(dir);
    fs::write(dir.join("dos.txt"), "one\r\nTWO\r\n").unwrap();

    let changes = shipped_commands("uncommitted").changes(dir).unwrap();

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

    let changes = shipped_commands("uncommitted").changes(dir).unwrap();

    assert_eq!(changes, vec![change(
        "run.sh",
        text("echo\n"),
        text("echo\n")
    )]);
}

/// A symbolic link holds its target's path, which is what git prints of it, and
/// no file of its own to read.
#[cfg(unix)]
#[test]
fn a_symbolic_link_is_read_as_git_prints_it() {
    let root = repository();
    let dir = root.path();
    fs::write(dir.join("target.txt"), "target\n").unwrap();
    commit(dir);
    symlink("target.txt", dir.join("link")).unwrap();
    git(dir, &["add", "--all"]);

    let changes = shipped_commands("uncommitted").changes(dir).unwrap();

    assert_eq!(changes, vec![change(
        "link",
        Side::Absent,
        text("target.txt")
    )]);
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

/// An assistant can name an argument's value, and git reads one starting with
/// `-` as an option: `--output=FILE` writes a file.
#[test]
fn an_argument_a_program_would_read_as_an_option_is_refused() {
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
        "The comparison `branch` can't run: The argument `base` starts with `-`, which the \
         command would read as an option: `--output=stolen`."
    );
    assert_eq!(
        new("base", ""),
        "The comparison `branch` can't run: The argument `base` is empty."
    );
    assert_eq!(
        new("head", "HEAD"),
        "The comparison `branch` can't run: The comparison takes no argument `head`; its \
         arguments are `base`."
    );
}

/// The shipped commands put `--end-of-options` before the argument they fill
/// in, so git reads a value that got past the check on arguments as a revision
/// and not as `--output`, which writes a file.
#[test]
fn git_reads_a_filled_in_argument_as_a_revision_whatever_it_holds() {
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

    let error = unchecked.changes(dir).unwrap_err();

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
        short.changes(dir).unwrap_err(),
        "The `diff` command of the comparison `short` printed only part of long.txt. It has to \
         print every line of a changed file as context: pass it `--unified=1000000`."
    );
}

#[test]
fn a_diff_command_that_fails_says_what_it_printed() {
    let root = repository();
    fs::write(root.path().join("a.txt"), "one\n").unwrap();
    commit(root.path());
    let bad = commands("bad", &["git", "diff", "no-such-revision", "--"]);

    let error = bad.changes(root.path()).unwrap_err();

    // The exit status reads differently on each platform, and git's message in
    // each version.
    assert!(
        error.starts_with(
            "The `diff` command of the comparison `bad`, `git diff no-such-revision --`, failed ("
        ),
        "{error}"
    );
    assert!(error.contains("no-such-revision"), "{error}");
}

#[test]
fn a_program_that_cannot_run_is_an_error() {
    let root = Utf8TempDir::new().unwrap();
    let missing = commands("missing", &["jp-review-test-no-such-program"]);

    let error = missing.changes(root.path()).unwrap_err();

    assert!(
        error.starts_with(
            "The `diff` command of the comparison `missing`, `jp-review-test-no-such-program`, \
             couldn't run: "
        ),
        "{error}"
    );
}

/// A diff naming one file, `a.txt`, whose working-tree side is `after`.
#[cfg(unix)]
fn diff_of_a(after: &str) -> String {
    format!("--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-one\n+{after}\n")
}

/// A file edited while the diff ran holds something else than the diff printed,
/// so the diff is read once more.
#[cfg(unix)]
#[test]
fn a_diff_the_working_tree_no_longer_matches_is_read_again() {
    let root = Utf8TempDir::new().unwrap();
    let dir = root.path();
    fs::write(dir.join("a.txt"), "ONE\n").unwrap();
    fs::write(dir.join("stale.diff"), diff_of_a("OLD")).unwrap();
    fs::write(dir.join("fresh.diff"), diff_of_a("ONE")).unwrap();
    // The first run prints the stale diff, and every later one the fresh one.
    let script =
        "echo run >> runs; if [ -e ran ]; then cat fresh.diff; else touch ran; cat stale.diff; fi";
    let twice = commands("twice", &["sh", "-c", script]);

    let changes = twice.changes(dir).unwrap();

    assert_eq!(changes, vec![change("a.txt", text("one\n"), text("ONE\n"))]);
    assert_eq!(fs::read_to_string(dir.join("runs")).unwrap(), "run\nrun\n");
}

#[cfg(unix)]
#[test]
fn a_diff_that_never_matches_the_working_tree_is_refused_after_two_runs() {
    let root = Utf8TempDir::new().unwrap();
    let dir = root.path();
    fs::write(dir.join("a.txt"), "ONE\n").unwrap();
    fs::write(dir.join("stale.diff"), diff_of_a("OLD")).unwrap();
    let stale = commands("stale", &["sh", "-c", "echo run >> runs; cat stale.diff"]);

    assert_eq!(
        stale.changes(dir).unwrap_err(),
        "The `diff` command of the comparison `stale` printed something other than a.txt holds in \
         the working tree, twice. A filter that rewrites the file when it is checked out causes \
         that, as does a file that keeps changing."
    );
    assert_eq!(fs::read_to_string(dir.join("runs")).unwrap(), "run\nrun\n");
}

/// `diff` exits with 1 when the files differ, which is its answer and no
/// failure.
#[cfg(unix)]
#[test]
fn a_diff_command_that_exits_with_one_found_differences() {
    let root = Utf8TempDir::new().unwrap();
    let dir = root.path();
    fs::write(dir.join("a.txt"), "ONE\n").unwrap();
    fs::write(dir.join("fresh.diff"), diff_of_a("ONE")).unwrap();
    let differs = commands("differs", &["sh", "-c", "cat fresh.diff; exit 1"]);

    assert_eq!(
        differs.changes(dir),
        Ok(vec![change("a.txt", text("one\n"), text("ONE\n"))])
    );
}

/// The file is read from the working tree next, so a path leading out of it is
/// no path of the comparison's.
#[test]
fn a_path_outside_the_workspace_is_refused() {
    assert_eq!(relative("./src/lib.rs"), Ok("src/lib.rs".to_owned()));
    assert_eq!(
        relative("../secrets.txt"),
        Err("The comparison names a path outside the workspace: ../secrets.txt".to_owned())
    );
    assert_eq!(
        relative("/etc/passwd"),
        Err("The comparison names a path outside the workspace: /etc/passwd".to_owned())
    );
    assert_eq!(
        relative("."),
        Err("The comparison names a path that is no file: `.`".to_owned())
    );
}

#[test]
fn lines_compare_without_their_line_endings() {
    assert!(same_lines(b"one\ntwo\n", b"one\r\ntwo\r\n"));
    assert!(!same_lines(b"one\ntwo\n", b"one\r\ntwo"));
    assert!(!same_lines(b"one\n", b"one\r"));
    assert_eq!(
        with_endings_of(b"a\nb".to_vec(), b"x\n", b"x\r\n"),
        b"a\r\nb"
    );
    assert_eq!(
        with_endings_of(b"a\r\nb\r\n".to_vec(), b"x\r\n", b"x\n"),
        b"a\nb\n"
    );
    assert_eq!(
        with_endings_of(b"a\r\nb\n".to_vec(), b"x\n", b"x\n"),
        b"a\r\nb\n"
    );
}
