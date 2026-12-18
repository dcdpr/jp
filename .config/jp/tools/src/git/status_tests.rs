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
        format_status(vec![], &HashSet::new(), false),
        "Working tree clean."
    );
}

#[test]
fn no_entries_under_requested_paths_does_not_claim_a_clean_tree() {
    assert_eq!(
        format_status(vec![], &HashSet::new(), true),
        "No changes under the given paths."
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
    // is, and with mixed statuses it counts them.
    assert_eq!(format_status(entries, &generated, false), indoc::indoc! {"
        <git_status>
        - src/lib.rs (modified, unstaged)
        - fixtures/ (generated, 2 files, modified, unstaged)
        - gen/ (generated, 2 files, 1 staged, 1 untracked)
        - Cargo.lock (generated, untracked)
        </git_status>"});
}

#[test]
fn a_fold_with_mixed_statuses_counts_staged_and_unstaged() {
    let entries = vec![
        entry("M ", "fixtures/a.snap"),
        entry(" M", "fixtures/b.snap"),
        entry(" D", "fixtures/c.snap"),
        entry("MM", "fixtures/d.snap"),
    ];
    let generated: HashSet<String> = [
        "fixtures/a.snap",
        "fixtures/b.snap",
        "fixtures/c.snap",
        "fixtures/d.snap",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();

    assert_eq!(format_status(entries, &generated, false), indoc::indoc! {"
        <git_status>
        - fixtures/ (generated, 4 files, 2 staged, 3 unstaged)
        </git_status>"});
}

#[test]
fn a_generated_rename_folds_under_its_new_path() {
    let entries = vec![
        entry("R ", "old.snap -> gen/new.snap"),
        entry("R ", "x -> gen/y.snap"),
    ];
    let generated: HashSet<String> = ["gen/new.snap".to_owned(), "gen/y.snap".to_owned()].into();

    assert_eq!(format_status(entries, &generated, false), indoc::indoc! {"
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

    assert_eq!(
        format_status(entries, &HashSet::new(), false),
        indoc::indoc! {"
        <git_status>
        - src/foo.rs (modified, unstaged)
        - new.txt (untracked)
        </git_status>"}
    );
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

/// Run `git_status_impl` with the given porcelain status output and `git
/// check-attr` response.
fn status_of(porcelain: &str, generated: &str) -> (String, MockProcessRunner) {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(STATUS)
        .returns_success(porcelain)
        .expect("git")
        .args(&["check-attr", "--stdin", "-z", "linguist-generated"])
        .returns_success(generated);

    let content = git_status_impl(dir.path(), &[], &runner, &[])
        .unwrap()
        .unwrap_content();

    (content, runner)
}

#[test]
fn an_unmerged_generated_file_is_listed_beside_its_folded_siblings() {
    let (content, _) = status_of(
        "UU fixtures/a.snap\nM  fixtures/b.snap\nM  fixtures/c.snap\n",
        concat!(
            "fixtures/a.snap\0linguist-generated\0set\0",
            "fixtures/b.snap\0linguist-generated\0set\0",
            "fixtures/c.snap\0linguist-generated\0set\0",
        ),
    );

    assert_eq!(content, indoc::indoc! {"
        <git_status>
        - fixtures/a.snap (unmerged, staged; unmerged, unstaged)
        - fixtures/b.snap (generated, modified, staged)
        - fixtures/c.snap (generated, modified, staged)
        </git_status>"});
}

#[test]
fn a_rename_out_of_a_hand_maintained_path_stays_listed() {
    let (content, runner) = status_of(
        "R  testdata/x.yml -> fixtures/x.yml\nM  fixtures/y.snap\n",
        concat!(
            "fixtures/x.yml\0linguist-generated\0set\0",
            "testdata/x.yml\0linguist-generated\0unspecified\0",
            "fixtures/y.snap\0linguist-generated\0set\0",
        ),
    );

    assert_eq!(content, indoc::indoc! {"
        <git_status>
        - testdata/x.yml -> fixtures/x.yml (renamed, staged)
        - fixtures/y.snap (generated, modified, staged)
        </git_status>"});
    assert_eq!(
        runner.calls()[1].stdin.as_deref(),
        Some("fixtures/x.yml\0testdata/x.yml\0fixtures/y.snap\0")
    );
}

#[test]
fn a_rename_between_generated_paths_is_folded() {
    let (content, _) = status_of(
        "R  fixtures/old.snap -> fixtures/new.snap\nM  fixtures/y.snap\n",
        concat!(
            "fixtures/new.snap\0linguist-generated\0set\0",
            "fixtures/old.snap\0linguist-generated\0set\0",
            "fixtures/y.snap\0linguist-generated\0set\0",
        ),
    );

    assert_eq!(content, indoc::indoc! {"
        <git_status>
        - fixtures/ (generated, 2 files, 2 staged)
        </git_status>"});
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

    let out = format_status(entries, &HashSet::new(), false);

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
