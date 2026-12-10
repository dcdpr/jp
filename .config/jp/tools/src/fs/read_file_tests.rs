use camino_tempfile::tempdir;
use ignore::gitignore::Gitignore;
use jp_tool::{Action, Context, Outcome};

use super::{super::utils::suppress_matcher, *};

#[tokio::test]
async fn test_fs_read_file() {
    struct TestCase {
        file_contents: String,
        start_line: Option<usize>,
        end_line: Option<usize>,
        expected: String,
    }

    let cases = vec![
        ("all content", TestCase {
            file_contents: "foo\nbar\nbaz\n".to_owned(),
            start_line: None,
            end_line: None,
            expected: "```txt\n1: foo\n2: bar\n3: baz\n4: \n```\n".to_owned(),
        }),
        ("start line", TestCase {
            file_contents: "foo\nbar\nbaz\n".to_owned(),
            start_line: Some(2),
            end_line: None,
            expected: "```txt\n2: bar\n3: baz\n4: \n```\n".to_owned(),
        }),
        ("end line", TestCase {
            file_contents: "foo\nbar\nbaz\n".to_owned(),
            start_line: None,
            end_line: Some(2),
            expected: "```txt\n1: foo\n2: bar\n... (truncated after line #2) ...\n```\n".to_owned(),
        }),
        ("start and end line", TestCase {
            file_contents: "foo\nbar\nbaz\n\n".to_owned(),
            start_line: Some(2),
            end_line: Some(2),
            expected: "```txt\n2: bar\n... (truncated after line #2) ...\n```\n".to_owned(),
        }),
    ];

    for (
        name,
        TestCase {
            file_contents,
            start_line,
            end_line,
            expected,
        },
    ) in cases
    {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("file.txt");

        std::fs::write(&path, file_contents).unwrap();

        let ctx = Context {
            root: tmp.path().to_path_buf(),
            action: Action::Run,
            access: None,
            workspace_id: "test".into(),
            conversation_id: "test".into(),
        };
        let result = fs_read_file(
            &ctx,
            &Gitignore::empty(),
            "file.txt".to_owned(),
            start_line,
            end_line,
            None,
        )
        .await
        .unwrap();

        let out = match result {
            Outcome::Success { content } => content,
            Outcome::Error { message, .. } => message,
            Outcome::NeedsInput { .. } => String::new(),
        };

        assert_eq!(out, expected, "failed test case '{name}'");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn reads_through_approved_external_mount() {
    use std::os::unix::fs::symlink;

    use jp_tool::{AccessPolicy, FsRule};

    let workspace = tempdir().unwrap();
    let external = tempdir().unwrap();
    let external_canonical = external.path().canonicalize_utf8().unwrap();
    std::fs::write(external_canonical.join("lib.rs"), "external contents\n").unwrap();

    // <ws>/fork -> <external>
    symlink(external.path(), workspace.path().join("fork")).unwrap();

    let ctx = Context {
        root: workspace.path().to_path_buf(),
        action: Action::Run,
        access: Some(AccessPolicy {
            fs: vec![
                FsRule::new("fork")
                    .with_external(true)
                    .with_approved_target(Some(external_canonical))
                    .with_read(true),
            ],
            ..AccessPolicy::default()
        }),
        workspace_id: "test".into(),
        conversation_id: "test".into(),
    };

    let result = fs_read_file(
        &ctx,
        &Gitignore::empty(),
        "fork/lib.rs".to_owned(),
        None,
        None,
        None,
    )
    .await
    .unwrap();

    let content = match result {
        Outcome::Success { content } => content,
        other => panic!("expected success, got {other:?}"),
    };
    assert!(
        content.contains("external contents"),
        "should read the external file through the mount: {content}"
    );
}

/// A mount of the workspace's parent does not give its files a second path.
#[cfg(unix)]
#[tokio::test]
async fn refuses_a_workspace_file_named_through_an_ancestor_mount() {
    use std::os::unix::fs::symlink;

    use jp_tool::{AccessPolicy, FsRule};

    let parent = tempdir().unwrap();
    let parent_canonical = parent.path().canonicalize_utf8().unwrap();
    let root = parent_canonical.join("ws");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("lib.rs"), "workspace contents\n").unwrap();
    symlink(&parent_canonical, root.join("up")).unwrap();

    let ctx = Context {
        root,
        action: Action::Run,
        access: Some(AccessPolicy {
            fs: vec![
                FsRule::new("").with_read(true),
                FsRule::new("up")
                    .with_external(true)
                    .with_approved_target(Some(parent_canonical))
                    .with_read(true),
            ],
            ..AccessPolicy::default()
        }),
        workspace_id: "test".into(),
        conversation_id: "test".into(),
    };

    let result = fs_read_file(
        &ctx,
        &Gitignore::empty(),
        "up/ws/lib.rs".to_owned(),
        None,
        None,
        None,
    )
    .await
    .unwrap();

    let Outcome::Error { message, .. } = result else {
        panic!("expected a refusal, got {result:?}");
    };
    assert_eq!(
        message,
        "Path 'up/ws/lib.rs' reaches the workspace through mount 'up'. Use 'lib.rs' instead."
    );
}

#[cfg(unix)]
#[tokio::test]
async fn read_through_internal_symlink_respects_deny_rule() {
    use std::os::unix::fs::symlink;

    use jp_tool::{AccessPolicy, FsRule};

    let workspace = tempdir().unwrap();
    let root = workspace.path().canonicalize_utf8().unwrap();
    std::fs::create_dir(root.join("secret")).unwrap();
    std::fs::write(root.join("secret/f.txt"), "classified").unwrap();
    // An in-workspace symlink to the denied directory.
    symlink(root.join("secret"), root.join("alias")).unwrap();

    let ctx = Context {
        root: root.clone(),
        action: Action::Run,
        access: Some(AccessPolicy {
            fs: vec![
                FsRule::new("").with_read(true),
                FsRule::new("secret").with_read(false),
            ],
            ..AccessPolicy::default()
        }),
        workspace_id: "test".into(),
        conversation_id: "test".into(),
    };

    // Direct read of the denied path is rejected.
    let direct = fs_read_file(
        &ctx,
        &Gitignore::empty(),
        "secret/f.txt".to_owned(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    assert!(
        matches!(direct, Outcome::Error { .. }),
        "direct read should be denied"
    );

    // Reaching it through the in-workspace symlink canonicalizes to `secret/`
    // and must be denied too — the symlink cannot dodge the deny rule.
    let via_alias = fs_read_file(
        &ctx,
        &Gitignore::empty(),
        "alias/f.txt".to_owned(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    assert!(
        matches!(via_alias, Outcome::Error { .. }),
        "symlinked read should be denied"
    );
}

#[tokio::test]
async fn refuses_a_suppressed_path() {
    // Naming a path outright is how the user hands a file to the model, so it is
    // normally enough. Suppression is the exception: the tool can read the file
    // — no access rule stops it — and declines to return it.
    let workspace = tempdir().unwrap();
    std::fs::create_dir(workspace.path().join(".git")).unwrap();
    std::fs::write(workspace.path().join(".git/HEAD"), "ref: refs/heads/main").unwrap();

    let ctx = Context {
        root: workspace.path().to_path_buf(),
        action: Action::Run,
        access: None,
        workspace_id: "test".into(),
        conversation_id: "test".into(),
    };

    let result = fs_read_file(
        &ctx,
        &suppress_matcher(workspace.path(), &[".git/".to_owned()]).unwrap(),
        ".git/HEAD".to_owned(),
        None,
        None,
        None,
    )
    .await
    .unwrap();

    let Outcome::Error { message, .. } = result else {
        panic!("expected a refusal, got: {result:?}");
    };
    // Normalized: a resolved path carries native separators, so the note reads
    // `.git\HEAD` on Windows.
    assert_eq!(
        message.replace('\\', "/"),
        "'.git/HEAD' is suppressed from this tool's results. If you need it, ask the user to \
         provide it."
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_pattern_naming_a_symlink_closes_that_route() {
    // Suppression matches the caller's own spelling as well as the canonical
    // form, so a pattern written against the link name is honored when a request
    // arrives through it.
    use std::os::unix::fs::symlink;

    let workspace = tempdir().unwrap();
    std::fs::create_dir(workspace.path().join("real")).unwrap();
    std::fs::write(workspace.path().join("real/secret.txt"), "shhh").unwrap();
    symlink("real", workspace.path().join("alias")).unwrap();

    let ctx = Context {
        root: workspace.path().to_path_buf(),
        action: Action::Run,
        access: None,
        workspace_id: "test".into(),
        conversation_id: "test".into(),
    };
    let suppress = suppress_matcher(workspace.path(), &["alias/".to_owned()]).unwrap();

    let via_alias = fs_read_file(
        &ctx,
        &suppress,
        "alias/secret.txt".to_owned(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    assert!(
        matches!(via_alias, Outcome::Error { .. }),
        "the configured spelling should be refused, got: {via_alias:?}"
    );

    // The other half of the same fact: a pattern naming a link closes that
    // spelling and nothing else. Patterns belong on real locations; matching the
    // as-written form is a convenience, not a boundary.
    let via_real = fs_read_file(
        &ctx,
        &suppress,
        "real/secret.txt".to_owned(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    assert!(
        matches!(via_real, Outcome::Success { .. }),
        "a pattern on the link name does not cover the target, got: {via_real:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn denies_in_workspace_path_with_no_matching_grant() {
    use jp_tool::{AccessPolicy, FsRule};

    let workspace = tempdir().unwrap();
    std::fs::write(workspace.path().join("secret.txt"), "nope").unwrap();

    // A policy that only grants an external mount; in-workspace reads with no
    // matching rule are default-denied.
    let ctx = Context {
        root: workspace.path().to_path_buf(),
        action: Action::Run,
        access: Some(AccessPolicy {
            fs: vec![FsRule::new("fork").with_external(true).with_read(true)],
            ..AccessPolicy::default()
        }),
        workspace_id: "test".into(),
        conversation_id: "test".into(),
    };

    let result = fs_read_file(
        &ctx,
        &Gitignore::empty(),
        "secret.txt".to_owned(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    assert!(matches!(result, Outcome::Error { .. }));
}

const TEN_LINES: &str = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\n";

fn range(start_line: usize, end_line: usize) -> LineRange {
    LineRange {
        start_line: Some(start_line),
        end_line: Some(end_line),
    }
}

/// Write `contents` to a temporary `file.txt`, call `fs_read_file`, and return
/// its output or error message.
async fn read(
    contents: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
    ranges: Option<Vec<LineRange>>,
) -> String {
    let tmp = tempdir().unwrap();
    std::fs::write(tmp.path().join("file.txt"), contents).unwrap();
    let ctx = Context {
        root: tmp.path().to_path_buf(),
        action: Action::Run,
        access: None,
        workspace_id: "test".into(),
        conversation_id: "test".into(),
    };

    let result = fs_read_file(
        &ctx,
        &Gitignore::empty(),
        "file.txt".to_owned(),
        start_line,
        end_line,
        ranges,
    )
    .await
    .unwrap();

    match result {
        Outcome::Success { content } => content,
        Outcome::Error { message, .. } => message,
        Outcome::NeedsInput { .. } => panic!("read_file never asks a question"),
    }
}

#[tokio::test]
async fn reads_several_ranges_in_one_block() {
    let out = read(TEN_LINES, None, None, Some(vec![range(1, 2), range(5, 6)])).await;

    assert_eq!(
        out,
        "```txt\n1: l1\n2: l2\n... (skipped to line #5) ...\n5: l5\n6: l6\n... (truncated after \
         line #6) ...\n```\n"
    );
}

#[tokio::test]
async fn sorts_and_merges_overlapping_and_adjacent_ranges() {
    // `3-3` is adjacent to `1-2` and `6-9` overlaps `5-6`, so each pair merges
    // into one contiguous range with no line printed twice.
    let ranges = vec![range(5, 6), range(1, 2), range(3, 3), range(6, 9)];
    let out = read(TEN_LINES, None, None, Some(ranges)).await;

    assert_eq!(
        out,
        "```txt\n1: l1\n2: l2\n3: l3\n... (skipped to line #5) ...\n5: l5\n6: l6\n7: l7\n8: \
         l8\n9: l9\n... (truncated after line #9) ...\n```\n"
    );
}

#[tokio::test]
async fn pads_line_numbers_to_the_widest_across_ranges() {
    let out = read(
        TEN_LINES,
        None,
        None,
        Some(vec![range(1, 1), range(10, 10)]),
    )
    .await;

    assert_eq!(
        out,
        "```txt\n 1: l1\n... (skipped to line #10) ...\n10: l10\n... (truncated after line #10) \
         ...\n```\n"
    );
}

#[tokio::test]
async fn refuses_ranges_alongside_start_or_end_line() {
    let out = read(TEN_LINES, Some(1), None, Some(vec![range(5, 6)])).await;

    assert_eq!(
        out,
        "Pass either `start_line` and `end_line`, or `ranges`, not both."
    );
}

#[tokio::test]
async fn refuses_empty_ranges() {
    let out = read(TEN_LINES, None, None, Some(vec![])).await;

    assert_eq!(out, "`ranges` must not be empty.");
}

#[tokio::test]
async fn reports_index_of_invalid_range() {
    let out = read(TEN_LINES, None, None, Some(vec![range(1, 2), range(0, 3)])).await;

    assert_eq!(out, "`ranges[1]`: `start_line` must be greater than 0.");
}
