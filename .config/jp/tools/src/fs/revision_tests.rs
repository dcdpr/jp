use camino_tempfile::tempdir;
use jp_process::MockProcessRunner;

use super::*;

const OID_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OID_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[test]
fn ls_tree_keeps_regular_blobs_only() {
    let stdout = format!(
        "100644 blob {OID_A}\tsrc/lib.rs\0100755 blob {OID_B}\tscript.sh\0120000 blob \
         {OID_A}\tlink\0160000 commit {OID_B}\tvendor/sub\0"
    );

    assert_eq!(parse_ls_tree(&stdout), vec![
        TrackedFile {
            path: "src/lib.rs".to_owned(),
            oid: OID_A.to_owned(),
        },
        TrackedFile {
            path: "script.sh".to_owned(),
            oid: OID_B.to_owned(),
        },
    ]);
}

#[test]
fn ls_tree_keeps_paths_with_spaces_and_tabs() {
    let stdout = format!("100644 blob {OID_A}\tdocs/a b\tc.md\0");

    assert_eq!(parse_ls_tree(&stdout), vec![TrackedFile {
        path: "docs/a b\tc.md".to_owned(),
        oid: OID_A.to_owned(),
    }]);
}

#[test]
fn batch_splits_objects_by_size() {
    let stdout = format!("{OID_A} blob 4\nfoo\n\n{OID_B} blob 3\nbar\n");

    let contents = parse_batch(&stdout, &[OID_A, OID_B]).unwrap();

    assert_eq!(contents, vec!["foo\n".to_owned(), "bar".to_owned()]);
}

#[test]
fn batch_reads_an_empty_blob() {
    let stdout = format!("{OID_A} blob 0\n\n{OID_B} blob 1\nx\n");

    let contents = parse_batch(&stdout, &[OID_A, OID_B]).unwrap();

    assert_eq!(contents, vec![String::new(), "x".to_owned()]);
}

#[test]
fn batch_finds_the_next_header_when_lossy_decoding_changed_the_size() {
    // The blob was two invalid bytes, which decoded to two three-byte
    // replacement characters: the declared size no longer lands on the end.
    let stdout = format!("{OID_A} blob 2\n\u{fffd}\u{fffd}\n{OID_B} blob 3\nbar\n");

    let contents = parse_batch(&stdout, &[OID_A, OID_B]).unwrap();

    assert_eq!(contents, vec![
        "\u{fffd}\u{fffd}".to_owned(),
        "bar".to_owned()
    ]);
}

#[test]
fn batch_rejects_an_unexpected_object() {
    let stdout = format!("{OID_B} blob 3\nbar\n");

    let error = parse_batch(&stdout, &[OID_A]).unwrap_err();

    assert_eq!(
        error.to_string(),
        format!("git cat-file returned {OID_B} where {OID_A} was expected")
    );
}

#[test]
fn batch_rejects_a_missing_object() {
    let stdout = format!("{OID_A} missing\n");

    let error = parse_batch(&stdout, &[OID_A]).unwrap_err();

    assert_eq!(
        error.to_string(),
        format!("unexpected git cat-file header: `{OID_A} missing`")
    );
}

#[test]
fn git_path_normalizes_to_forward_slashes() {
    assert_eq!(git_path("./src/../src/lib.rs").unwrap(), "src/lib.rs");
    assert_eq!(git_path("docs/").unwrap(), "docs");
}

#[test]
fn git_path_refuses_an_escape() {
    assert_eq!(
        git_path("../outside.rs").unwrap_err(),
        "Path must not escape the workspace root."
    );
}

#[test]
fn git_path_refuses_an_absolute_path() {
    assert_eq!(
        git_path("/etc/hosts").unwrap_err(),
        "Path must be relative."
    );
}

#[test]
fn resolve_passes_the_name_after_end_of_options() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(&[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            "--output=/tmp/leak",
        ])
        .returns(jp_process::ProcessOutput {
            stdout: String::new(),
            stderr: String::new(),
            status: jp_process::ExitCode::from_code(1),
        });

    let resolved = Revision::resolve(dir.path(), "--output=/tmp/leak", &runner, &[]).unwrap();

    assert_eq!(
        resolved.err().as_deref(),
        Some("Revision `--output=/tmp/leak` does not name a commit.")
    );
}

#[test]
fn resolve_peels_the_resolved_id_not_the_name() {
    // `:/<text>` searches commit messages up to the end of the name, so the
    // peel goes on the id the name resolved to.
    let dir = tempdir().unwrap();
    let peel = format!("{OID_A}^{{commit}}");
    let runner = MockProcessRunner::builder()
        .expect("git")
        .args(&[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            ":/Fix checkout",
        ])
        .returns_success(format!("{OID_A}\n"))
        .expect("git")
        .args(&[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &peel,
        ])
        .returns_success(format!("{OID_B}\n"))
        // The tree listed is the peeled commit's.
        .expect("git")
        .args(&["ls-tree", "-r", "-z", OID_B])
        .returns_success(format!("100644 blob {OID_A}\tlib.rs\0"));

    let revision = Revision::resolve(dir.path(), ":/Fix checkout", &runner, &[])
        .unwrap()
        .unwrap();

    assert_eq!(revision.tracked, vec![TrackedFile {
        path: "lib.rs".to_owned(),
        oid: OID_A.to_owned(),
    }]);
}

#[test]
fn locate_reports_what_a_path_names_in_the_commit() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .returns_success(format!("{OID_A}\n"))
        .expect("git")
        .returns_success(format!("{OID_A}\n"))
        .expect("git")
        .returns_success(format!(
            "100644 blob {OID_A}\tsrc/lib.rs\0120000 blob {OID_B}\tlink\0"
        ));
    let revision = Revision::resolve(dir.path(), "HEAD", &runner, &[])
        .unwrap()
        .unwrap();

    assert_eq!(revision.locate("./src/lib.rs").unwrap().kind, Kind::File);
    assert_eq!(revision.locate("src").unwrap().kind, Kind::Directory);
    assert_eq!(revision.locate("sr").unwrap().kind, Kind::Missing);
    // A symlink is not a file the commit tracks.
    assert_eq!(revision.locate("link").unwrap().kind, Kind::Missing);
}

#[test]
fn read_asks_for_the_blob_of_the_located_file() {
    let dir = tempdir().unwrap();
    let runner = MockProcessRunner::builder()
        .expect("git")
        .returns_success(format!("{OID_A}\n"))
        .expect("git")
        .returns_success(format!("{OID_A}\n"))
        .expect("git")
        .returns_success(format!(
            "100644 blob {OID_A}\ta.rs\0100644 blob {OID_B}\tb.rs\0"
        ))
        .expect("git")
        .args(&["cat-file", "--batch"])
        .returns_success(format!("{OID_B} blob 6\nfn b()\n"));
    let revision = Revision::resolve(dir.path(), "HEAD", &runner, &[])
        .unwrap()
        .unwrap();

    let file = revision.locate("b.rs").unwrap();
    let contents = revision.read(&file).unwrap();

    assert_eq!(contents, "fn b()");
    assert_eq!(
        runner.calls()[3].stdin.as_deref(),
        Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n")
    );
}
