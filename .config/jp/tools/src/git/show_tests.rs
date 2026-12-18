use camino_tempfile::tempdir;
use jp_process::MockProcessRunner;

use super::*;

const HEADER: &str = "abc123full\0abc123\0Alice\x002024-06-01T10:00:00+00:00\0feat: add \
                      widget\n\nSplit widget into separate module.";

fn sample_show_output() -> String {
    let stats = concat!("\0\0", "42\t10\tsrc/widget.rs\0", "5\t3\tsrc/lib.rs\0");

    format!("{HEADER}{STAT_SEPARATOR}{stats}")
}

fn text(path: &str, insertions: u64, deletions: u64) -> FileStat {
    FileStat {
        path: path.into(),
        source: None,
        lines: Some(LineCounts {
            insertions,
            deletions,
        }),
    }
}

fn binary(path: &str) -> FileStat {
    FileStat {
        path: path.into(),
        source: None,
        lines: None,
    }
}

fn generated(paths: &[&str]) -> HashSet<String> {
    paths.iter().map(|path| (*path).to_owned()).collect()
}

fn render(files: &[FileStat], generated: &HashSet<String>) -> String {
    to_list_with_root(fold_generated(files, generated), "files")
}

#[test]
fn parses_show_output() {
    let show = parse_show_output(&sample_show_output()).unwrap();

    assert_eq!(show.short_hash, "abc123");
    assert_eq!(show.author, "Alice");
    assert_eq!(
        show.message,
        "feat: add widget\n\nSplit widget into separate module."
    );
    assert_eq!(show.files, [
        text("src/widget.rs", 42, 10),
        text("src/lib.rs", 5, 3)
    ]);
}

#[test]
fn parses_binary_file_stat() {
    let raw = format!("{HEADER}{STAT_SEPARATOR}\n-\t-\timage.png\0");

    let show = parse_show_output(&raw).unwrap();

    assert_eq!(show.files, [binary("image.png")]);
}

#[test]
fn parses_a_rename_from_its_two_path_fields() {
    let stats = concat!(
        "\n",
        "3\t1\t\0src/old name.rs\0src/new name.rs\0",
        "1\t0\tb.rs\0",
    );
    let raw = format!("{HEADER}{STAT_SEPARATOR}{stats}");

    let show = parse_show_output(&raw).unwrap();

    assert_eq!(show.files, [
        FileStat {
            path: "src/new name.rs".into(),
            source: Some("src/old name.rs".into()),
            lines: Some(LineCounts {
                insertions: 3,
                deletions: 1,
            }),
        },
        text("b.rs", 1, 0),
    ]);
}

#[test]
fn parses_no_file_changes() {
    let header = "abc\0abc\0A\x002024-01-01\0empty commit";
    let raw = format!("{header}{STAT_SEPARATOR}\n");

    let show = parse_show_output(&raw).unwrap();
    assert_eq!(show.files, [] as [FileStat; 0]);
}

const BATCH_CHECK: &[&str] = &["cat-file", "--batch-check=%(objectname) %(objecttype)"];

const CHECK_ATTR: &[&str] = &["check-attr", "--stdin", "-z", "linguist-generated"];

fn show_args(object: &str, paths: &[&str]) -> Vec<String> {
    let mut args = vec![
        "show".to_owned(),
        format!("--format={SHOW_FORMAT}{STAT_SEPARATOR}"),
        "--numstat".to_owned(),
        "-z".to_owned(),
    ];
    if !paths.is_empty() {
        args.push("--sparse".to_owned());
    }
    args.extend([
        "--end-of-options".to_owned(),
        format!("{object}^{{commit}}"),
        "--".to_owned(),
    ]);
    args.extend(paths.iter().map(|path| (*path).to_owned()));

    args
}

/// A runner that resolves the revision to `abc123full` of type `kind`, then
/// answers `git show` with the sample output, and `git check-attr` with no
/// generated files.
fn resolving_to(kind: &str) -> MockProcessRunner {
    let args = show_args("abc123full", &[]);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    MockProcessRunner::builder()
        .expect("git")
        .args(BATCH_CHECK)
        .returns_success(format!("abc123full {kind}\n"))
        .expect("git")
        .args(&args)
        .returns_success(sample_show_output())
        .expect("git")
        .args(CHECK_ATTR)
        .returns_success(concat!(
            "src/widget.rs\0linguist-generated\0unspecified\0",
            "src/lib.rs\0linguist-generated\0unspecified\0",
        ))
}

/// A runner for a commit touching `src/lib.rs` and two fixtures marked
/// generated in `.gitattributes`.
///
/// `git show` is expected to receive `paths`, and answers with all three files
/// regardless of `paths`.
fn showing_fixtures(paths: &[&str]) -> MockProcessRunner {
    let args = show_args("abc123full", paths);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let stats = concat!(
        "\0\0",
        "5\t3\tsrc/lib.rs\0",
        "10\t0\ttests/fixtures/a.snap\0",
        "2\t2\ttests/fixtures/b.snap\0",
    );

    MockProcessRunner::builder()
        .expect("git")
        .args(BATCH_CHECK)
        .returns_success("abc123full commit\n")
        .expect("git")
        .args(&args)
        .returns_success(format!("{HEADER}{STAT_SEPARATOR}{stats}"))
        .expect("git")
        .args(CHECK_ATTR)
        .returns_success(concat!(
            "src/lib.rs\0linguist-generated\0unspecified\0",
            "tests/fixtures/a.snap\0linguist-generated\0set\0",
            "tests/fixtures/b.snap\0linguist-generated\0set\0",
        ))
}

#[test]
fn basic_show() {
    let dir = tempdir().unwrap();
    let runner = resolving_to("commit");

    let content = git_show_impl(dir.path(), "abc123", &[], &runner, &[])
        .unwrap()
        .unwrap_content();

    // Spelled out line by line: the message's blank line carries the
    // indentation, which an editor would strip from a multi-line literal.
    assert_eq!(
        content,
        concat!(
            "<git_show>\n",
            "  <hash>abc123full</hash>\n",
            "  <short_hash>abc123</short_hash>\n",
            "  <author>Alice</author>\n",
            "  <date>2024-06-01T10:00:00+00:00</date>\n",
            "  <message>\n",
            "    feat: add widget\n",
            "    \n",
            "    Split widget into separate module.\n",
            "  </message>\n",
            "  <files>\n",
            "  - src/widget.rs (+42,-10)\n",
            "  - src/lib.rs (+5,-3)\n",
            "  </files>\n",
            "</git_show>",
        )
    );
}

#[test]
fn generated_files_are_folded_into_their_directory() {
    let dir = tempdir().unwrap();
    let runner = showing_fixtures(&[]);

    let content = git_show_impl(dir.path(), "abc123", &[], &runner, &[])
        .unwrap()
        .unwrap_content();

    let files = content.split_once("  <files>\n").unwrap().1;
    assert_eq!(files, indoc::indoc! {"
          - src/lib.rs (+5,-3)
          - tests/fixtures/ (generated, 2 files, +12,-2)
          </files>
        </git_show>"});
    assert_eq!(
        runner.calls()[2].stdin.as_deref(),
        Some("src/lib.rs\0tests/fixtures/a.snap\0tests/fixtures/b.snap\0")
    );
}

#[test]
fn requested_paths_reach_git_and_unfold_matching_files() {
    let dir = tempdir().unwrap();
    let paths = ["src/lib.rs".to_owned(), "tests/fixtures/".to_owned()];
    let runner = showing_fixtures(&["src/lib.rs", "tests/fixtures/"]);

    let content = git_show_impl(dir.path(), "abc123", &paths, &runner, &[])
        .unwrap()
        .unwrap_content();

    let files = content.split_once("  <files>\n").unwrap().1;
    assert_eq!(files, indoc::indoc! {"
          - src/lib.rs (+5,-3)
          - tests/fixtures/a.snap (+10)
          - tests/fixtures/b.snap (+2,-2)
          </files>
        </git_show>"});
}

#[test]
fn a_requested_directory_holding_other_changes_keeps_its_generated_files_folded() {
    let dir = tempdir().unwrap();
    let paths = [".".to_owned()];
    let runner = showing_fixtures(&["."]);

    let content = git_show_impl(dir.path(), "abc123", &paths, &runner, &[])
        .unwrap()
        .unwrap_content();

    let files = content.split_once("  <files>\n").unwrap().1;
    assert_eq!(files, indoc::indoc! {"
          - src/lib.rs (+5,-3)
          - tests/fixtures/ (generated, 2 files, +12,-2)
          </files>
        </git_show>"});
}

#[test]
fn paths_matching_nothing_say_so() {
    let dir = tempdir().unwrap();
    let args = show_args("abc123full", &["missing/"]);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(BATCH_CHECK)
        .returns_success("abc123full commit\n")
        .expect("git")
        .args(&args)
        .returns_success(format!("{HEADER}{STAT_SEPARATOR}\n"));
    let paths = ["missing/".to_owned()];

    let content = git_show_impl(dir.path(), "abc123", &paths, &runner, &[])
        .unwrap()
        .unwrap_content();

    let files = content.split_once("  </message>\n").unwrap().1;
    assert_eq!(
        files,
        "  <files>No changed files under the given paths.</files>\n</git_show>"
    );
}

#[test]
fn a_failing_attribute_lookup_is_reported() {
    let dir = tempdir().unwrap();
    let args = show_args("abc123full", &[]);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(BATCH_CHECK)
        .returns_success("abc123full commit\n")
        .expect("git")
        .args(&args)
        .returns_success(sample_show_output())
        .expect("git")
        .args(CHECK_ATTR)
        .returns_error("fatal: bad attribute\n");

    let outcome = git_show_impl(dir.path(), "abc123", &[], &runner, &[]).unwrap();

    let jp_tool::Outcome::Error { message, .. } = outcome else {
        panic!("expected an error, got {outcome:?}");
    };
    assert_eq!(message, "git check-attr failed: fatal: bad attribute");
}

#[test]
fn an_annotated_tag_is_peeled_to_its_commit() {
    // `resolving_to` expects `git show abc123full^{commit}`, which is what
    // peels the tag.
    let dir = tempdir().unwrap();
    let runner = resolving_to("tag");

    let content = git_show_impl(dir.path(), "v1.0", &[], &runner, &[])
        .unwrap()
        .unwrap_content();

    assert!(content.contains("  <short_hash>abc123</short_hash>"));
}

#[test]
fn a_blob_revision_is_refused_without_running_git_show() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(BATCH_CHECK)
        .returns_success("0123abcd blob\n");

    let outcome = git_show_impl(dir.path(), "HEAD~1:src/lib.rs", &[], &runner, &[]).unwrap();

    let jp_tool::Outcome::Error { message, .. } = outcome else {
        panic!("expected an error, got {outcome:?}");
    };
    assert_eq!(
        message,
        "Revision `HEAD~1:src/lib.rs` names a blob, not a commit. `git_show` shows commits only. \
         To read a file as it was at a revision, use `fs_read_file` with its `revision` argument."
    );
}

#[test]
fn an_unknown_revision_is_reported_as_not_found() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(BATCH_CHECK)
        .returns_success("no such ref missing\n");

    let outcome = git_show_impl(dir.path(), "no such ref", &[], &runner, &[]).unwrap();

    let jp_tool::Outcome::Error { message, .. } = outcome else {
        panic!("expected an error, got {outcome:?}");
    };
    assert_eq!(message, "Revision `no such ref` not found.");
}

#[test]
fn show_git_error() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::error("fatal: not a git repository");

    let outcome = git_show_impl(dir.path(), "abc", &[], &runner, &[]).unwrap();
    assert!(outcome.into_content().is_none(), "expected error outcome");
}

#[test]
fn option_like_revision_is_passed_on_stdin() {
    // The revision reaches git only as a line of `--batch-check` input, so an
    // option-shaped value like `--output=/tmp/leak` is looked up as an object
    // name, not parsed as an option to `git show`.
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(BATCH_CHECK)
        .returns_success("--output=/tmp/leak missing\n");

    let outcome = git_show_impl(dir.path(), "--output=/tmp/leak", &[], &runner, &[]).unwrap();

    assert!(outcome.into_content().is_none(), "expected error outcome");
    let calls = runner.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].stdin.as_deref(), Some("--output=/tmp/leak\n"));
}

#[test]
fn a_multi_line_revision_is_refused_without_running_git() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::never_called();

    let outcome = git_show_impl(dir.path(), "HEAD\nHEAD~1", &[], &runner, &[]).unwrap();

    assert!(outcome.into_content().is_none(), "expected error outcome");
}

#[test]
fn show_missing_separator_errors() {
    let result = parse_show_output("some garbage output without separator");
    assert!(result.is_err());
}

#[test]
fn file_stat_format_insertions_only() {
    assert_eq!(
        Folded::File(&text("foo.rs", 5, 0)).to_string(),
        "foo.rs (+5)"
    );
}

#[test]
fn file_stat_format_deletions_only() {
    assert_eq!(
        Folded::File(&text("foo.rs", 0, 3)).to_string(),
        "foo.rs (-3)"
    );
}

#[test]
fn file_stat_format_both() {
    assert_eq!(
        Folded::File(&text("foo.rs", 10, 2)).to_string(),
        "foo.rs (+10,-2)"
    );
}

#[test]
fn file_stat_format_binary() {
    assert_eq!(
        Folded::File(&binary("img.png")).to_string(),
        "img.png (binary)"
    );
}

#[test]
fn file_stat_format_unchanged_lines() {
    // A pure rename, or a mode change, adds and removes nothing.
    assert_eq!(Folded::File(&text("run.sh", 0, 0)).to_string(), "run.sh");
}

#[test]
fn file_stat_format_rename() {
    let stat = FileStat {
        path: "src/new.rs".into(),
        source: Some("src/old.rs".into()),
        lines: Some(LineCounts {
            insertions: 1,
            deletions: 0,
        }),
    };

    assert_eq!(
        Folded::File(&stat).to_string(),
        "src/old.rs => src/new.rs (+1)"
    );
}

#[test]
fn folds_generated_files_under_the_deepest_directory_they_share() {
    // `crates/llm/tests` holds only generated changes, so the fold starts
    // there, and is named after `fixtures`, the directory all of them share.
    let files = [
        text("crates/llm/src/lib.rs", 5, 3),
        text("crates/llm/tests/fixtures/a/one.snap", 2, 1),
        binary("crates/llm/tests/fixtures/a/two.png"),
        text("crates/llm/tests/fixtures/b/three.snap", 2, 1),
        text("docs/index.md", 1, 0),
    ];
    let generated = generated(&[
        "crates/llm/tests/fixtures/a/one.snap",
        "crates/llm/tests/fixtures/a/two.png",
        "crates/llm/tests/fixtures/b/three.snap",
    ]);

    assert_eq!(render(&files, &generated), indoc::indoc! {"
        <files>
        - crates/llm/src/lib.rs (+5,-3)
        - crates/llm/tests/fixtures/ (generated, 3 files, +4,-2)
        - docs/index.md (+1)
        </files>"});
}

#[test]
fn a_lone_generated_file_keeps_its_path() {
    let files = [
        text("Cargo.lock", 12, 4),
        text("src/lib.rs", 1, 0),
        binary("src/generated.bin"),
    ];
    let generated = generated(&["Cargo.lock", "src/generated.bin"]);

    assert_eq!(render(&files, &generated), indoc::indoc! {"
        <files>
        - Cargo.lock (generated, +12,-4)
        - src/lib.rs (+1)
        - src/generated.bin (generated, binary)
        </files>"});
}

#[test]
fn generated_files_beside_a_visible_change_are_not_grouped() {
    // `src`, the only directory above the two snapshots, also holds the
    // change to `src/lib.rs`, so they have no directory to fold into.
    let files = [
        text("src/a.snap", 1, 0),
        text("src/b.snap", 1, 0),
        text("src/lib.rs", 1, 0),
    ];
    let generated = generated(&["src/a.snap", "src/b.snap"]);

    assert_eq!(render(&files, &generated), indoc::indoc! {"
        <files>
        - src/a.snap (generated, +1)
        - src/b.snap (generated, +1)
        - src/lib.rs (+1)
        </files>"});
}

#[test]
fn a_fold_is_listed_where_its_first_file_is() {
    let files = [
        text("a/gen/one.snap", 1, 0),
        text("a/lib.rs", 1, 0),
        text("b/gen/two.snap", 1, 0),
        text("b/gen/three.snap", 1, 0),
        text("c.rs", 1, 0),
    ];
    let generated = generated(&["a/gen/one.snap", "b/gen/two.snap", "b/gen/three.snap"]);

    assert_eq!(render(&files, &generated), indoc::indoc! {"
        <files>
        - a/gen/one.snap (generated, +1)
        - a/lib.rs (+1)
        - b/gen/ (generated, 2 files, +2)
        - c.rs (+1)
        </files>"});
}
