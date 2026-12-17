use camino_tempfile::tempdir;
use jp_process::MockProcessRunner;

use super::*;

fn sample_show_output() -> String {
    let header = "abc123full\0abc123\0Alice\x002024-06-01T10:00:00+00:00\0feat: add \
                  widget\n\nSplit widget into separate module.";
    let stats = "\n42\t10\tsrc/widget.rs\n5\t3\tsrc/lib.rs\n";

    format!("{header}{STAT_SEPARATOR}{stats}")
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
    assert_eq!(show.files.len(), 2);
    assert_eq!(show.files[0], FileStat {
        path: "src/widget.rs".into(),
        insertions: "42".into(),
        deletions: "10".into(),
    });
    assert_eq!(show.files[1], FileStat {
        path: "src/lib.rs".into(),
        insertions: "5".into(),
        deletions: "3".into(),
    });
}

#[test]
fn parses_binary_file_stat() {
    let header = "abc\0abc\0A\x002024-01-01\0msg";
    let stats = "\n-\t-\timage.png\n";
    let raw = format!("{header}{STAT_SEPARATOR}{stats}");

    let show = parse_show_output(&raw).unwrap();
    assert_eq!(show.files.len(), 1);
    assert_eq!(show.files[0].path, "image.png");
    assert_eq!(show.files[0].insertions, "-");
    assert_eq!(show.files[0].deletions, "-");
}

#[test]
fn parses_no_file_changes() {
    let header = "abc\0abc\0A\x002024-01-01\0empty commit";
    let raw = format!("{header}{STAT_SEPARATOR}\n");

    let show = parse_show_output(&raw).unwrap();
    assert_eq!(show.files, [] as [FileStat; 0]);
}

const BATCH_CHECK: &[&str] = &["cat-file", "--batch-check=%(objectname) %(objecttype)"];

fn show_args(object: &str) -> Vec<String> {
    vec![
        "show".to_owned(),
        format!("--format={SHOW_FORMAT}{STAT_SEPARATOR}"),
        "--numstat".to_owned(),
        "--end-of-options".to_owned(),
        format!("{object}^{{commit}}"),
    ]
}

/// A runner that resolves the revision to `abc123full` of type `kind`, then
/// answers `git show` with the sample output.
fn resolving_to(kind: &str) -> MockProcessRunner {
    let args = show_args("abc123full");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    MockProcessRunner::builder()
        .expect("git")
        .args(BATCH_CHECK)
        .returns_success(format!("abc123full {kind}\n"))
        .expect("git")
        .args(&args)
        .returns_success(sample_show_output())
}

#[test]
fn basic_show() {
    let dir = tempdir().unwrap();
    let runner = resolving_to("commit");

    let content = git_show_impl(dir.path(), "abc123", &runner, &[])
        .unwrap()
        .unwrap_content();

    assert!(content.contains("  <short_hash>abc123</short_hash>"));
    assert!(content.contains("feat: add widget"));
    assert!(content.contains("  <files>\n  - src/widget.rs (+42,-10)\n"));
    assert!(content.contains("  - src/lib.rs (+5,-3)\n  </files>\n"));
}

#[test]
fn an_annotated_tag_is_peeled_to_its_commit() {
    // `resolving_to` expects `git show abc123full^{commit}`, which is what
    // peels the tag.
    let dir = tempdir().unwrap();
    let runner = resolving_to("tag");

    let content = git_show_impl(dir.path(), "v1.0", &runner, &[])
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

    let outcome = git_show_impl(dir.path(), "HEAD~1:src/lib.rs", &runner, &[]).unwrap();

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

    let outcome = git_show_impl(dir.path(), "no such ref", &runner, &[]).unwrap();

    let jp_tool::Outcome::Error { message, .. } = outcome else {
        panic!("expected an error, got {outcome:?}");
    };
    assert_eq!(message, "Revision `no such ref` not found.");
}

#[test]
fn show_git_error() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::error("fatal: not a git repository");

    let outcome = git_show_impl(dir.path(), "abc", &runner, &[]).unwrap();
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

    let outcome = git_show_impl(dir.path(), "--output=/tmp/leak", &runner, &[]).unwrap();

    assert!(outcome.into_content().is_none(), "expected error outcome");
    let calls = runner.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].stdin.as_deref(), Some("--output=/tmp/leak\n"));
}

#[test]
fn a_multi_line_revision_is_refused_without_running_git() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::never_called();

    let outcome = git_show_impl(dir.path(), "HEAD\nHEAD~1", &runner, &[]).unwrap();

    assert!(outcome.into_content().is_none(), "expected error outcome");
}

#[test]
fn show_missing_separator_errors() {
    let result = parse_show_output("some garbage output without separator");
    assert!(result.is_err());
}

#[test]
fn file_stat_format_insertions_only() {
    let stat = FileStat {
        path: "foo.rs".into(),
        insertions: "5".into(),
        deletions: "0".into(),
    };
    assert_eq!(stat.to_string(), "foo.rs (+5)");
}

#[test]
fn file_stat_format_deletions_only() {
    let stat = FileStat {
        path: "foo.rs".into(),
        insertions: "0".into(),
        deletions: "3".into(),
    };
    assert_eq!(stat.to_string(), "foo.rs (-3)");
}

#[test]
fn file_stat_format_both() {
    let stat = FileStat {
        path: "foo.rs".into(),
        insertions: "10".into(),
        deletions: "2".into(),
    };
    assert_eq!(stat.to_string(), "foo.rs (+10,-2)");
}

#[test]
fn file_stat_format_binary() {
    let stat = FileStat {
        path: "img.png".into(),
        insertions: "-".into(),
        deletions: "-".into(),
    };
    assert_eq!(stat.to_string(), "img.png (binary)");
}
