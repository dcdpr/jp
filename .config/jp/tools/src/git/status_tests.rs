use camino_tempfile::tempdir;
use jp_process::MockProcessRunner;

use super::*;

#[test]
fn parses_porcelain_entries() {
    let stdout = " M src/foo.rs\n?? new.txt\nA  staged.rs\nR  old.rs -> new.rs\n";
    let entries = parse_status(stdout);

    assert_eq!(entries.len(), 4);
    assert_eq!(entries[0], StatusEntry {
        code: " M".into(),
        path: "src/foo.rs".into(),
    });
    assert_eq!(entries[1], StatusEntry {
        code: "??".into(),
        path: "new.txt".into(),
    });
    assert_eq!(entries[2], StatusEntry {
        code: "A ".into(),
        path: "staged.rs".into(),
    });
    assert_eq!(entries[3], StatusEntry {
        code: "R ".into(),
        path: "old.rs -> new.rs".into(),
    });
}

#[test]
fn keeps_leading_space_in_path() {
    // Porcelain is a fixed `XY<space>PATH`; only the one separator after the
    // status code is stripped, so a path that itself begins with spaces must
    // survive intact (the dirty-tree check relies on the real path).
    let entries = parse_status("??   leading.rs\n");

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0], StatusEntry {
        code: "??".into(),
        path: "  leading.rs".into(),
    });
}

#[test]
fn describes_codes() {
    assert_eq!(describe("??"), "untracked");
    assert_eq!(describe(" M"), "modified, unstaged");
    assert_eq!(describe("M "), "modified, staged");
    assert_eq!(describe("MM"), "modified, staged; modified, unstaged");
    assert_eq!(describe("A "), "added, staged");
    assert_eq!(describe("D "), "deleted, staged");
    assert_eq!(describe("R "), "renamed, staged");
}

#[test]
fn formats_clean_tree() {
    assert_eq!(
        format_status(vec![], &HashSet::new()),
        "Working tree clean."
    );
}

fn entry(code: &str, path: &str) -> StatusEntry {
    StatusEntry {
        code: code.into(),
        path: path.into(),
    }
}

#[test]
fn folds_generated_entries_naming_a_shared_status() {
    let entries = vec![
        entry(" M", "src/lib.rs"),
        entry(" M", "fixtures/a.snap"),
        entry(" M", "fixtures/b.snap"),
        entry("??", "Cargo.lock"),
        entry("??", "gen/one.snap"),
        entry("A ", "gen/two.snap"),
    ];
    let generated: HashSet<String> = [
        "fixtures/a.snap",
        "fixtures/b.snap",
        "Cargo.lock",
        "gen/one.snap",
        "gen/two.snap",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();

    // Tracked entries sort first, so the `gen/` fold sits where `gen/two.snap`
    // is, and with mixed statuses it names none.
    assert_eq!(format_status(entries, &generated), indoc::indoc! {"
        <git_status>
        - src/lib.rs (modified, unstaged)
        - fixtures/ (generated, 2 files, modified, unstaged)
        - gen/ (generated, 2 files)
        - Cargo.lock (generated, untracked)
        </git_status>"});
}

#[test]
fn a_generated_rename_folds_under_its_new_path() {
    let entries = vec![
        entry("R ", "old.snap -> gen/new.snap"),
        entry("R ", "x -> gen/y.snap"),
    ];
    let generated: HashSet<String> = ["gen/new.snap".to_owned(), "gen/y.snap".to_owned()].into();

    assert_eq!(format_status(entries, &generated), indoc::indoc! {"
        <git_status>
        - gen/ (generated, 2 files, renamed, staged)
        </git_status>"});
}

#[test]
fn formats_entries_as_one_bulleted_block() {
    let entries = vec![
        StatusEntry {
            code: " M".into(),
            path: "src/foo.rs".into(),
        },
        StatusEntry {
            code: "??".into(),
            path: "new.txt".into(),
        },
    ];

    assert_eq!(format_status(entries, &HashSet::new()), indoc::indoc! {"
        <git_status>
        - src/foo.rs (modified, unstaged)
        - new.txt (untracked)
        </git_status>"});
}

#[test]
fn basic_status() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(STATUS)
        .returns_success(" M src/foo.rs\n?? new.txt\n")
        .expect("git")
        .args(&["check-attr", "--stdin", "-z", "linguist-generated"])
        .returns_success("");

    let content = git_status_impl(dir.path(), &[], &runner, &[])
        .unwrap()
        .unwrap_content();

    assert!(content.contains("- src/foo.rs (modified, unstaged)"));
    assert!(content.contains("- new.txt (untracked)"));
}

const STATUS: &[&str] = &[
    "-c",
    "core.quotePath=false",
    "status",
    "--porcelain",
    "--untracked-files=all",
];

#[test]
fn requests_all_untracked_files() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(STATUS)
        .returns_success("");

    let _outcome = git_status_impl(dir.path(), &[], &runner, &[]).unwrap();
}

#[test]
fn a_requested_directory_of_generated_files_is_listed() {
    let dir = tempdir().unwrap();
    let mut args = STATUS.to_vec();
    args.extend(["--", "fixtures/"]);
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(&args)
        .returns_success(" M fixtures/a.snap\n M fixtures/b.snap\n")
        .expect("git")
        .args(&["check-attr", "--stdin", "-z", "linguist-generated"])
        .returns_success(concat!(
            "fixtures/a.snap\0linguist-generated\0set\0",
            "fixtures/b.snap\0linguist-generated\0set\0",
        ));

    let content = git_status_impl(dir.path(), &["fixtures/".to_owned()], &runner, &[])
        .unwrap()
        .unwrap_content();

    assert_eq!(content, indoc::indoc! {"
        <git_status>
        - fixtures/a.snap (modified, unstaged)
        - fixtures/b.snap (modified, unstaged)
        </git_status>"});
}

#[test]
fn caps_untracked_but_always_shows_tracked() {
    // A large untracked directory must not bury the tracked edits the guard
    // exists to surface: tracked changes are shown in full, untracked are
    // capped with a count of the remainder.
    let mut entries = vec![StatusEntry {
        code: " M".into(),
        path: "src/keep.rs".into(),
    }];
    for i in 0..(MAX_UNTRACKED + 50) {
        entries.push(StatusEntry {
            code: "??".into(),
            path: format!("junk/{i}.tmp"),
        });
    }

    let out = format_status(entries, &HashSet::new());

    assert!(
        out.contains("- src/keep.rs (modified, unstaged)"),
        "tracked change must always show"
    );
    // The count of withheld files is not one of the entries, so it sits below
    // the block rather than inside it.
    assert!(
        out.ends_with("</git_status>\n\n50 more untracked files not shown (output truncated)."),
        "unexpected tail: {}",
        &out[out.len() - 100..]
    );
    assert_eq!(out.matches("(untracked)").count(), MAX_UNTRACKED);
}

#[test]
fn clean_tree_via_runner() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::success("");

    let content = git_status_impl(dir.path(), &[], &runner, &[])
        .unwrap()
        .unwrap_content();

    assert_eq!(content, "Working tree clean.");
}

#[test]
fn status_git_error() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::error("fatal: not a git repository");

    let outcome = git_status_impl(dir.path(), &[], &runner, &[]).unwrap();
    assert!(outcome.into_content().is_none(), "expected error outcome");
}
