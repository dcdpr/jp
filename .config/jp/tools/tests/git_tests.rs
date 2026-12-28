//! Integration tests for git tools against real git binary.
//!
//! Every test calls `tools::run()` with the same `Context` and `Tool` structs
//! that production uses, ensuring we test the full public interface.
#![expect(
    clippy::tests_outside_test_module,
    reason = "integration tests need no cfg(test) module: rust-lang/rust-clippy#11024"
)]

use std::{fs, process::Command};

use camino::{Utf8Path, Utf8PathBuf};
use camino_tempfile::Utf8TempDir;
use jp_tool::{AccessPolicy, Action, Context, FsRule, Outcome};
use serde_json::{Map, Value, json};
use tools::Tool;

fn has_git() -> bool {
    which::which("git").is_ok()
}

fn init_repo() -> (Utf8TempDir, Utf8PathBuf) {
    let dir = camino_tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();

    git(&root, &["init"]);
    git(&root, &["config", "user.email", "test@test.com"]);
    git(&root, &["config", "user.name", "Test"]);

    fs::write(root.join(".gitkeep"), "").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "init"]);

    (dir, root)
}

/// Run a raw git command, isolated from system config.
fn git(root: &Utf8Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "")
        .env("GIT_CONFIG_SYSTEM", "")
        .output()
        .unwrap();

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        panic!("git {args:?} failed: {stderr}");
    }

    String::from_utf8(output.stdout).unwrap()
}

fn staged_content(root: &Utf8Path, path: &str) -> String {
    let output = Command::new("git")
        .args(["show", &format!(":{path}")])
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "")
        .env("GIT_CONFIG_SYSTEM", "")
        .output()
        .unwrap();

    String::from_utf8(output.stdout).unwrap()
}

fn ctx(root: &Utf8Path) -> Context {
    Context {
        root: root.to_owned(),
        action: Action::Run,
        access: None,
        workspace_id: "test".into(),
        conversation_id: "test".into(),
    }
}

/// Build the shared tool options that isolate git from host config.
///
/// Without this, tools that spawn git via `DuctProcessRunner` would inherit the
/// developer's (or CI runner's) global git configuration, which can cause flaky
/// failures (e.g. `commit.gpgsign = true`, global hooks, etc.).
fn git_options() -> Map<String, Value> {
    json!({
        "env": {
            "GIT_CONFIG_GLOBAL": "",
            "GIT_CONFIG_SYSTEM": ""
        }
    })
    .as_object()
    .unwrap()
    .clone()
}

fn tool(name: &str, arguments: &Value) -> Tool {
    Tool {
        name: name.to_string(),
        arguments: arguments.as_object().unwrap().clone(),
        answers: Map::new(),
        options: git_options(),
    }
}

/// Build a tool whose `root` option redirects it at another checkout.
fn tool_with_root(name: &str, arguments: &Value, root: &str) -> Tool {
    let mut options = git_options();
    options.insert("root".to_string(), json!(root));

    Tool {
        name: name.to_string(),
        arguments: arguments.as_object().unwrap().clone(),
        answers: Map::new(),
        options,
    }
}

fn tool_with_answers(name: &str, arguments: &Value, answers: &Value) -> Tool {
    Tool {
        name: name.to_string(),
        arguments: arguments.as_object().unwrap().clone(),
        answers: answers.as_object().unwrap().clone(),
        options: git_options(),
    }
}

/// Call `tools::run` and return the success content, panicking on error.
async fn run_ok(ctx: Context, t: Tool) -> String {
    let name = t.name.clone();
    let outcome = tools::run(ctx, t).await.unwrap();
    match outcome {
        Outcome::Success { content } => content,
        other => panic!("{name} did not succeed: {other:?}"),
    }
}

/// Call `tools::run` and return the Outcome directly.
async fn run_outcome(ctx: Context, t: Tool) -> Outcome {
    tools::run(ctx, t).await.unwrap()
}

/// Init a second repository at `relative` inside `root`, with one commit.
///
/// The outer repository is left unaware of it: without a `root` option the git
/// tools see the outer history, which is what the redirect tests contrast
/// against.
fn init_nested_repo(root: &Utf8Path, relative: &str) -> Utf8PathBuf {
    let nested = root.join(relative);
    fs::create_dir_all(&nested).unwrap();

    git(&nested, &["init"]);
    git(&nested, &["config", "user.email", "nested@test.com"]);
    git(&nested, &["config", "user.name", "Nested"]);

    fs::write(nested.join("nested.txt"), "nested\n").unwrap();
    git(&nested, &["add", "."]);
    git(&nested, &["commit", "-m", "nested repository commit"]);

    nested
}

/// Commit a file with given content, then modify it in the working tree.
fn commit_then_modify(root: &Utf8Path, path: &str, original: &str, modified: &str) {
    fs::write(root.join(path), original).unwrap();
    git(root, &["add", path]);
    git(root, &["commit", "-m", &format!("add {path}")]);
    fs::write(root.join(path), modified).unwrap();
}

/// 20-line fixture used by the offset-correction regression tests.
fn lines_1_to_20() -> String {
    let mut s = String::new();
    for i in 1..=20 {
        use std::fmt::Write as _;
        writeln!(s, "line{i}").unwrap();
    }
    s
}

/// Extract content-addressed patch IDs from a `git_list_patches` XML response.
fn extract_patch_ids(xml: &str) -> Vec<String> {
    xml.lines()
        .filter_map(|line| {
            let l = line.trim();
            l.strip_prefix("<id>")
                .and_then(|s| s.strip_suffix("</id>"))
                .map(str::to_string)
        })
        .collect()
}

/// Fetch the content-addressed patch IDs for a single file in file order.
///
/// Tests that need to stage a hunk by position pull the IDs through this
/// helper, since the staging tools no longer accept positional indices.
async fn patch_ids(root: &Utf8Path, path: &str) -> Vec<String> {
    let raw = run_ok(
        ctx(root),
        tool("git_list_patches", &json!({"files": [path]})),
    )
    .await;
    extract_patch_ids(&raw)
}

/// Without the redirect, `git_log` reports the outer repository's history, so
/// the nested subject appearing is only possible if git ran in the nested
/// checkout.
#[tokio::test]
async fn a_configured_root_reads_the_nested_repository() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    init_nested_repo(&root, "nested");

    let content = run_ok(ctx(&root), tool_with_root("git_log", &json!({}), "nested")).await;

    assert!(
        content.contains("nested repository commit"),
        "got: {content}"
    );
    assert!(!content.contains("subject: init"), "got: {content}");
}

/// The negative control for the redirect tests: the same fixture, read without
/// a redirect, shows the outer history and none of the nested one.
/// An empty value is also how a config layer unloads a previously-set root.
#[tokio::test]
async fn an_empty_root_keeps_the_workspace_repository() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    init_nested_repo(&root, "nested");

    let content = run_ok(ctx(&root), tool_with_root("git_log", &json!({}), "")).await;

    assert!(content.contains("subject: init"), "got: {content}");
    assert!(
        !content.contains("nested repository commit"),
        "got: {content}"
    );
}

/// The outer repository has the nested directory untracked, so a status that
/// forgot the redirect would report `nested/...` rather than the paths inside
/// it.
#[tokio::test]
async fn a_configured_root_stats_the_nested_working_tree() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    let nested = init_nested_repo(&root, "nested");
    fs::write(nested.join("scratch.txt"), "scratch\n").unwrap();

    let content = run_ok(
        ctx(&root),
        tool_with_root("git_status", &json!({}), "nested"),
    )
    .await;

    assert_eq!(
        content,
        "<git_status>\n- scratch.txt (untracked)\n</git_status>"
    );
}

/// A root one directory above the repository is the accident that would send
/// every write tool at the enclosing repository instead.
#[tokio::test]
async fn a_root_without_a_git_directory_is_refused() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    init_nested_repo(&root, "vendor/project");

    let outcome = run_outcome(
        ctx(&root),
        tool_with_root("git_commit", &json!({"message": "nope"}), "vendor"),
    )
    .await;

    let Outcome::Error { message, .. } = outcome else {
        panic!("expected the missing `.git` to be refused");
    };
    assert!(message.contains("no `.git`"), "got: {message}");
    assert!(message.contains("enclosing repository"), "got: {message}");
}

/// Git's own message never mentions where it ran, so a failure under a redirect
/// reads as a failure in the workspace repository.
#[tokio::test]
async fn a_failure_under_a_redirect_names_the_repository_git_ran_in() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    init_nested_repo(&root, "nested");

    let outcome = run_outcome(
        ctx(&root),
        tool_with_root(
            "git_show",
            &json!({"revision": "nonexistent_ref_xyz"}),
            "nested",
        ),
    )
    .await;

    let Outcome::Error { message, .. } = outcome else {
        panic!("expected a bad revision to fail");
    };
    assert!(message.contains("git ran in"), "got: {message}");
    assert!(message.contains("nested"), "got: {message}");
}

#[tokio::test]
async fn add_intent_marks_untracked_file() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("new.rs"), "fn main() {}\n").unwrap();

    let content = run_ok(
        ctx(&root),
        tool("git_add_intent", &json!({"paths": ["new.rs"]})),
    )
    .await;

    assert!(content.contains("1 file"));
    assert!(content.contains("intent-to-add"));

    // Verify the file is now visible to diff-files.
    let diff = git(&root, &["diff-files", "--name-only"]);
    assert!(diff.contains("new.rs"));
}

#[tokio::test]
async fn add_intent_multiple_files() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("a.rs"), "a\n").unwrap();
    fs::write(root.join("b.rs"), "b\n").unwrap();

    let content = run_ok(
        ctx(&root),
        tool("git_add_intent", &json!({"paths": ["a.rs", "b.rs"]})),
    )
    .await;

    assert!(content.contains("2 files"));
}

#[tokio::test]
async fn list_patches_without_files_discovers_all_changes() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "a.rs", "old_a\n", "new_a\n");
    commit_then_modify(&root, "b.rs", "old_b\n", "new_b\n");

    // No `files` argument — should discover both changed files.
    let content = run_ok(ctx(&root), tool("git_list_patches", &json!({}))).await;

    assert!(content.contains("<path>a.rs</path>"));
    assert!(content.contains("<path>b.rs</path>"));
    assert!(content.contains("-old_a"));
    assert!(content.contains("+new_a"));
    assert!(content.contains("-old_b"));
    assert!(content.contains("+new_b"));
}

/// With the default `core.quotePath`, git escapes non-ASCII names in line-based
/// output.
#[tokio::test]
async fn list_patches_discovers_a_file_with_a_non_ascii_name() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "café.txt", "old\n", "new\n");

    let content = run_ok(ctx(&root), tool("git_list_patches", &json!({}))).await;

    let expected = run_ok(
        ctx(&root),
        tool("git_list_patches", &json!({"files": ["café.txt"]})),
    )
    .await;
    assert!(expected.contains("<path>café.txt</path>"), "{expected}");
    assert_eq!(content, expected);
}

#[tokio::test]
async fn list_patches_shows_hunks_with_line_indices() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "f.rs", "aaa\nbbb\n", "AAA\nbbb\n");

    let content = run_ok(
        ctx(&root),
        tool("git_list_patches", &json!({"files": ["f.rs"]})),
    )
    .await;

    assert!(content.contains("<path>f.rs</path>"));
    assert_eq!(extract_patch_ids(&content).len(), 1);
    assert!(content.contains("[0] -aaa"));
    assert!(content.contains("[1] +AAA"));
}

#[tokio::test]
async fn list_patches_multiple_hunks() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "m.rs", "a\nb\nc\nd\ne\n", "A\nb\nc\nd\nE\n");

    let content = run_ok(
        ctx(&root),
        tool("git_list_patches", &json!({"files": ["m.rs"]})),
    )
    .await;

    let ids = extract_patch_ids(&content);
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert!(content.contains("[0] -a"));
    assert!(content.contains("[1] +A"));
    assert!(content.contains("[0] -e"));
    assert!(content.contains("[1] +E"));
}

#[tokio::test]
async fn list_patches_no_changes() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("clean.rs"), "unchanged\n").unwrap();
    git(&root, &["add", "clean.rs"]);
    git(&root, &["commit", "-m", "add clean"]);

    let content = run_ok(
        ctx(&root),
        tool("git_list_patches", &json!({"files": ["clean.rs"]})),
    )
    .await;

    // No patches, just the empty wrapper.
    assert!(!content.contains("<id>"));
}

#[tokio::test]
async fn list_patches_missing_file_warns() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "real.rs", "old\n", "new\n");

    let content = run_ok(
        ctx(&root),
        tool(
            "git_list_patches",
            &json!({"files": ["ghost.rs", "real.rs"]}),
        ),
    )
    .await;

    assert!(content.contains("File not found: ghost.rs"));
    assert!(content.contains("<path>real.rs</path>"));
}

#[tokio::test]
async fn list_patches_intent_to_add_file() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("new.rs"), "line1\nline2\n").unwrap();

    run_ok(
        ctx(&root),
        tool("git_add_intent", &json!({"paths": ["new.rs"]})),
    )
    .await;

    let content = run_ok(
        ctx(&root),
        tool("git_list_patches", &json!({"files": ["new.rs"]})),
    )
    .await;

    assert!(content.contains("+line1"));
    assert!(content.contains("+line2"));
}

#[tokio::test]
async fn list_patches_deleted_file() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("doomed.rs"), "line1\nline2\nline3\n").unwrap();
    git(&root, &["add", "doomed.rs"]);
    git(&root, &["commit", "-m", "add doomed"]);

    // Delete the file in the working tree.
    fs::remove_file(root.join("doomed.rs")).unwrap();

    let content = run_ok(
        ctx(&root),
        tool("git_list_patches", &json!({"files": ["doomed.rs"]})),
    )
    .await;

    // All lines show as removals.
    assert!(content.contains("-line1"));
    assert!(content.contains("-line2"));
    assert!(content.contains("-line3"));
    // No "File not found" warning — git knows about this file.
    assert!(!content.contains("not found"));
}

#[tokio::test]
async fn stage_deleted_file_via_stage_patch() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("bye.rs"), "content\n").unwrap();
    git(&root, &["add", "bye.rs"]);
    git(&root, &["commit", "-m", "add bye"]);

    fs::remove_file(root.join("bye.rs")).unwrap();

    // Stage the deletion.
    let ids = patch_ids(&root, "bye.rs").await;
    run_ok(
        ctx(&root),
        tool_with_answers(
            "git_stage_patch",
            &json!({"patches": [{"path": "bye.rs", "ids": [&ids[0]]}]}),
            &json!({"stage_changes": true}),
        ),
    )
    .await;

    // Verify the file is staged as deleted.
    let status = git(&root, &["status", "--porcelain"]);
    assert!(
        status.contains("D  bye.rs"),
        "expected 'D  bye.rs' in status, got: {status:?}"
    );
}

#[tokio::test]
async fn stage_patch_single_hunk() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "s.rs", "old\n", "new\n");

    let ids = patch_ids(&root, "s.rs").await;
    let content = run_ok(
        ctx(&root),
        tool_with_answers(
            "git_stage_patch",
            &json!({"patches": [{"path": "s.rs", "ids": [&ids[0]]}]}),
            &json!({"stage_changes": true}),
        ),
    )
    .await;

    assert_eq!(content, "Patch applied.");
    assert_eq!(staged_content(&root, "s.rs"), "new\n");
}

#[tokio::test]
async fn stage_patch_non_last_hunk() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "nl.rs", "a\nb\nc\nd\ne\n", "A\nb\nc\nd\nE\n");

    // Stage only the FIRST hunk (a→A), which is not the last.
    let ids = patch_ids(&root, "nl.rs").await;
    run_ok(
        ctx(&root),
        tool_with_answers(
            "git_stage_patch",
            &json!({"patches": [{"path": "nl.rs", "ids": [&ids[0]]}]}),
            &json!({"stage_changes": true}),
        ),
    )
    .await;

    assert_eq!(staged_content(&root, "nl.rs"), "A\nb\nc\nd\ne\n");
}

#[tokio::test]
async fn stage_patch_selective_hunk() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "sel.rs", "a\nb\nc\nd\ne\n", "A\nb\nc\nd\nE\n");

    // Stage only the second hunk (e→E).
    let ids = patch_ids(&root, "sel.rs").await;
    run_ok(
        ctx(&root),
        tool_with_answers(
            "git_stage_patch",
            &json!({"patches": [{"path": "sel.rs", "ids": [&ids[1]]}]}),
            &json!({"stage_changes": true}),
        ),
    )
    .await;

    assert_eq!(staged_content(&root, "sel.rs"), "a\nb\nc\nd\nE\n");
}

#[tokio::test]
async fn stage_patch_needs_input_without_answers() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "q.rs", "old\n", "new\n");

    let ids = patch_ids(&root, "q.rs").await;
    let outcome = run_outcome(
        ctx(&root),
        tool(
            "git_stage_patch",
            &json!({"patches": [{"path": "q.rs", "ids": [&ids[0]]}]}),
        ),
    )
    .await;

    assert!(
        matches!(outcome, Outcome::NeedsInput { .. }),
        "Expected NeedsInput, got {outcome:?}"
    );
}

#[tokio::test]
async fn stage_patch_declined() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "no.rs", "old\n", "new\n");

    let ids = patch_ids(&root, "no.rs").await;
    let content = run_ok(
        ctx(&root),
        tool_with_answers(
            "git_stage_patch",
            &json!({"patches": [{"path": "no.rs", "ids": [&ids[0]]}]}),
            &json!({"stage_changes": false}),
        ),
    )
    .await;

    assert_eq!(content, "Changes not staged.");
    assert_eq!(staged_content(&root, "no.rs"), "old\n");
}

#[tokio::test]
async fn stage_patch_lines_partial_hunk() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "adj.rs", "aaa\nbbb\nccc\n", "AAA\nBBB\nccc\n");

    // The hunk has 4 lines: [0]-aaa [1]-bbb [2]+AAA [3]+BBB
    // Stage only the first replacement (lines 0 and 2).
    let ids = patch_ids(&root, "adj.rs").await;
    let content = run_ok(
        ctx(&root),
        tool(
            "git_stage_patch_lines",
            &json!({"path": "adj.rs", "patch_id": &ids[0], "lines": [0, 2]}),
        ),
    )
    .await;

    assert_eq!(content, "Patch applied.");
    assert_eq!(staged_content(&root, "adj.rs"), "AAA\nbbb\nccc\n");
}

#[tokio::test]
async fn stage_patch_lines_second_replacement() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "adj2.rs", "aaa\nbbb\nccc\n", "AAA\nBBB\nccc\n");

    // Stage only the second replacement (lines 1 and 3).
    let ids = patch_ids(&root, "adj2.rs").await;
    run_ok(
        ctx(&root),
        tool(
            "git_stage_patch_lines",
            &json!({"path": "adj2.rs", "patch_id": &ids[0], "lines": [1, 3]}),
        ),
    )
    .await;

    assert_eq!(staged_content(&root, "adj2.rs"), "aaa\nBBB\nccc\n");
}

#[tokio::test]
async fn stage_patch_lines_all_lines_same_as_full_hunk() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "all.rs", "old\n", "new\n");

    let ids = patch_ids(&root, "all.rs").await;
    run_ok(
        ctx(&root),
        tool(
            "git_stage_patch_lines",
            &json!({"path": "all.rs", "patch_id": &ids[0], "lines": [0, 1]}),
        ),
    )
    .await;

    assert_eq!(staged_content(&root, "all.rs"), "new\n");
}

#[tokio::test]
async fn stage_patch_lines_pure_insertion_into_tracked_file() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    // Insert a new line between existing lines.
    commit_then_modify(&root, "ins.rs", "aaa\nbbb\nccc\n", "aaa\nbbb\nNEW\nccc\n");

    // The diff inserts NEW after line 2: @@ -2,0 +3,1 @@
    let ids = patch_ids(&root, "ins.rs").await;
    run_ok(
        ctx(&root),
        tool(
            "git_stage_patch_lines",
            &json!({"path": "ins.rs", "patch_id": &ids[0], "lines": [0]}),
        ),
    )
    .await;

    // The insertion must land AFTER "bbb", not before it.
    assert_eq!(staged_content(&root, "ins.rs"), "aaa\nbbb\nNEW\nccc\n");
}

#[tokio::test]
async fn stage_patch_lines_pure_addition_from_intent_to_add() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("new.rs"), "line1\nline2\nline3\n").unwrap();

    run_ok(
        ctx(&root),
        tool("git_add_intent", &json!({"paths": ["new.rs"]})),
    )
    .await;

    // Stage only first two lines.
    let ids = patch_ids(&root, "new.rs").await;
    run_ok(
        ctx(&root),
        tool(
            "git_stage_patch_lines",
            &json!({"path": "new.rs", "patch_id": &ids[0], "lines": [0, 1]}),
        ),
    )
    .await;

    assert_eq!(staged_content(&root, "new.rs"), "line1\nline2\n");
    assert_eq!(
        fs::read_to_string(root.join("new.rs")).unwrap(),
        "line1\nline2\nline3\n"
    );
}

#[tokio::test]
async fn stage_patch_lines_with_range() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "rng.rs", "aaa\nbbb\nccc\n", "AAA\nBBB\nccc\n");

    // Hunk: [0]-aaa [1]-bbb [2]+AAA [3]+BBB
    // Stage all four lines via a single range.
    let ids = patch_ids(&root, "rng.rs").await;
    run_ok(
        ctx(&root),
        tool(
            "git_stage_patch_lines",
            &json!({"path": "rng.rs", "patch_id": &ids[0], "lines": ["0:3"]}),
        ),
    )
    .await;

    assert_eq!(staged_content(&root, "rng.rs"), "AAA\nBBB\nccc\n");
}

#[tokio::test]
async fn stage_patch_lines_mixed_integers_and_ranges() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "mix2.rs", "aaa\nbbb\nccc\n", "AAA\nBBB\nccc\n");

    // Hunk: [0]-aaa [1]-bbb [2]+AAA [3]+BBB
    // Stage only the first replacement using mixed format: integer 0, range "2:2".
    let ids = patch_ids(&root, "mix2.rs").await;
    run_ok(
        ctx(&root),
        tool(
            "git_stage_patch_lines",
            &json!({"path": "mix2.rs", "patch_id": &ids[0], "lines": [0, "2:2"]}),
        ),
    )
    .await;

    assert_eq!(staged_content(&root, "mix2.rs"), "AAA\nbbb\nccc\n");
}

#[tokio::test]
async fn stage_patch_lines_out_of_range_error() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "oob.rs", "old\n", "new\n");

    let ids = patch_ids(&root, "oob.rs").await;
    let result = tools::run(
        ctx(&root),
        tool(
            "git_stage_patch_lines",
            &json!({"path": "oob.rs", "patch_id": &ids[0], "lines": [99]}),
        ),
    )
    .await;

    assert!(result.is_err(), "Expected error for out-of-range line");
}

#[tokio::test]
async fn stage_patch_lines_empty_lines_error() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "empty.rs", "old\n", "new\n");

    let ids = patch_ids(&root, "empty.rs").await;
    let result = tools::run(
        ctx(&root),
        tool(
            "git_stage_patch_lines",
            &json!({"path": "empty.rs", "patch_id": &ids[0], "lines": []}),
        ),
    )
    .await;

    assert!(result.is_err(), "Expected error for empty lines");
}

#[tokio::test]
async fn diff_shows_unstaged_changes() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "d.rs", "before\n", "after\n");

    let content = run_ok(
        ctx(&root),
        tool(
            "git_diff",
            &json!({"paths": ["d.rs"], "status": "unstaged"}),
        ),
    )
    .await;

    assert!(content.contains("-before"));
    assert!(content.contains("+after"));
}

#[tokio::test]
async fn diff_without_paths_diffs_entire_repo() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "x.rs", "old_x\n", "new_x\n");
    commit_then_modify(&root, "y.rs", "old_y\n", "new_y\n");

    let content = run_ok(ctx(&root), tool("git_diff", &json!({"status": "unstaged"}))).await;

    assert!(content.contains("-old_x"));
    assert!(content.contains("+new_x"));
    assert!(content.contains("-old_y"));
    assert!(content.contains("+new_y"));
}

#[tokio::test]
async fn diff_cached_shows_staged_changes() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "dc.rs", "before\n", "after\n");

    // Stage the change.
    let ids = patch_ids(&root, "dc.rs").await;
    run_ok(
        ctx(&root),
        tool_with_answers(
            "git_stage_patch",
            &json!({"patches": [{"path": "dc.rs", "ids": [&ids[0]]}]}),
            &json!({"stage_changes": true}),
        ),
    )
    .await;

    let content = run_ok(
        ctx(&root),
        tool("git_diff", &json!({"paths": ["dc.rs"], "status": "staged"})),
    )
    .await;

    assert!(content.contains("-before"));
    assert!(content.contains("+after"));
}

#[tokio::test]
async fn diff_unstaged_excludes_staged_changes() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "sep.rs", "before\n", "after\n");

    // Stage the change.
    let ids = patch_ids(&root, "sep.rs").await;
    run_ok(
        ctx(&root),
        tool_with_answers(
            "git_stage_patch",
            &json!({"patches": [{"path": "sep.rs", "ids": [&ids[0]]}]}),
            &json!({"stage_changes": true}),
        ),
    )
    .await;

    // Unstaged diff must be empty — the change is fully staged.
    let unstaged = run_ok(
        ctx(&root),
        tool(
            "git_diff",
            &json!({"paths": ["sep.rs"], "status": "unstaged"}),
        ),
    )
    .await;
    assert!(
        !unstaged.contains("-before") && !unstaged.contains("+after"),
        "unstaged diff should not contain staged changes, got: {unstaged}"
    );
}

#[tokio::test]
async fn unstage_reverts_staged_changes() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "u.rs", "old\n", "new\n");

    let ids = patch_ids(&root, "u.rs").await;
    run_ok(
        ctx(&root),
        tool_with_answers(
            "git_stage_patch",
            &json!({"patches": [{"path": "u.rs", "ids": [&ids[0]]}]}),
            &json!({"stage_changes": true}),
        ),
    )
    .await;

    assert_eq!(staged_content(&root, "u.rs"), "new\n");

    let content = run_ok(ctx(&root), tool("git_unstage", &json!({"paths": ["u.rs"]}))).await;

    assert_eq!(content, "Changes unstaged.");
    assert_eq!(staged_content(&root, "u.rs"), "old\n");
}

#[tokio::test]
async fn commit_staged_changes() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "c.rs", "v1\n", "v2\n");

    let ids = patch_ids(&root, "c.rs").await;
    run_ok(
        ctx(&root),
        tool_with_answers(
            "git_stage_patch",
            &json!({"patches": [{"path": "c.rs", "ids": [&ids[0]]}]}),
            &json!({"stage_changes": true}),
        ),
    )
    .await;

    let content = run_ok(
        ctx(&root),
        tool("git_commit", &json!({"message": "update c.rs"})),
    )
    .await;

    assert!(content.contains("update c.rs"));

    // After commit, no staged diff remains.
    let diff = git(&root, &["diff", "--cached", "--name-only"]);
    assert_eq!(diff.trim(), "");
}

#[tokio::test]
async fn full_workflow_add_intent_list_stage_lines_commit() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();

    // New untracked file with 3 lines.
    fs::write(root.join("feature.rs"), "fn a() {}\nfn b() {}\nfn c() {}\n").unwrap();

    // Intent-to-add.
    run_ok(
        ctx(&root),
        tool("git_add_intent", &json!({"paths": ["feature.rs"]})),
    )
    .await;

    // List patches — all lines are additions.
    let patches = run_ok(
        ctx(&root),
        tool("git_list_patches", &json!({"files": ["feature.rs"]})),
    )
    .await;

    assert!(patches.contains("[0] +fn a() {}"));
    assert!(patches.contains("[1] +fn b() {}"));
    assert!(patches.contains("[2] +fn c() {}"));

    // Stage only the first two functions.
    let ids = extract_patch_ids(&patches);
    run_ok(
        ctx(&root),
        tool(
            "git_stage_patch_lines",
            &json!({"path": "feature.rs", "patch_id": &ids[0], "lines": [0, 1]}),
        ),
    )
    .await;

    assert_eq!(
        staged_content(&root, "feature.rs"),
        "fn a() {}\nfn b() {}\n"
    );

    // Commit.
    run_ok(
        ctx(&root),
        tool("git_commit", &json!({"message": "add a and b"})),
    )
    .await;

    // The third line remains unstaged in the working tree.
    let remaining = fs::read_to_string(root.join("feature.rs")).unwrap();
    assert_eq!(remaining, "fn a() {}\nfn b() {}\nfn c() {}\n");
}

#[tokio::test]
async fn stage_unstage_restage_roundtrip() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "rt.rs", "v1\n", "v2\n");

    // Stage.
    let ids = patch_ids(&root, "rt.rs").await;
    run_ok(
        ctx(&root),
        tool_with_answers(
            "git_stage_patch",
            &json!({"patches": [{"path": "rt.rs", "ids": [&ids[0]]}]}),
            &json!({"stage_changes": true}),
        ),
    )
    .await;

    assert_eq!(staged_content(&root, "rt.rs"), "v2\n");

    // Unstage.
    run_ok(
        ctx(&root),
        tool("git_unstage", &json!({"paths": ["rt.rs"]})),
    )
    .await;

    assert_eq!(staged_content(&root, "rt.rs"), "v1\n");

    // Re-stage via stage_patch_lines this time. Re-list because the index
    // changed; the new ID is content-addressed and stable across this
    // round-trip, but we still resolve it through the listing.
    let ids = patch_ids(&root, "rt.rs").await;
    run_ok(
        ctx(&root),
        tool(
            "git_stage_patch_lines",
            &json!({"path": "rt.rs", "patch_id": &ids[0], "lines": [0, 1]}),
        ),
    )
    .await;

    assert_eq!(staged_content(&root, "rt.rs"), "v2\n");
}

#[tokio::test]
async fn log_lists_recent_commits() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "a.rs", "v1\n", "v2\n");
    git(&root, &["add", "a.rs"]);
    git(&root, &["commit", "-m", "update a.rs"]);

    let content = run_ok(ctx(&root), tool("git_log", &json!({}))).await;

    assert!(content.contains("update a.rs"));
    assert!(content.contains("init"));
    assert!(content.contains("short_hash: "));
}

#[tokio::test]
async fn log_filters_by_query() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "b.rs", "v1\n", "v2\n");
    git(&root, &["add", "b.rs"]);
    git(&root, &["commit", "-m", "feat: add widget"]);

    commit_then_modify(&root, "c.rs", "v1\n", "v2\n");
    git(&root, &["add", "c.rs"]);
    git(&root, &["commit", "-m", "fix: correct typo"]);

    let content = run_ok(ctx(&root), tool("git_log", &json!({"query": "widget"}))).await;

    assert!(content.contains("widget"));
    assert!(!content.contains("typo"));
}

#[tokio::test]
async fn log_filters_by_path() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "x.rs", "v1\n", "v2\n");
    git(&root, &["add", "x.rs"]);
    git(&root, &["commit", "-m", "change x"]);

    commit_then_modify(&root, "y.rs", "v1\n", "v2\n");
    git(&root, &["add", "y.rs"]);
    git(&root, &["commit", "-m", "change y"]);

    let content = run_ok(ctx(&root), tool("git_log", &json!({"paths": ["x.rs"]}))).await;

    assert!(content.contains("change x"));
    assert!(!content.contains("change y"));
}

#[tokio::test]
async fn log_respects_count() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    for i in 0..5 {
        let path = format!("{i}.rs");
        fs::write(root.join(&path), format!("v{i}\n")).unwrap();
        git(&root, &["add", &path]);
        git(&root, &["commit", "-m", &format!("commit {i}")]);
    }

    let content = run_ok(ctx(&root), tool("git_log", &json!({"count": 2}))).await;

    // Should have exactly 2 log entries.
    assert!(content.contains("commit 4"));
    assert!(content.contains("commit 3"));
    assert!(!content.contains("commit 2"));
}

#[tokio::test]
async fn log_empty_result() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();

    let content = run_ok(
        ctx(&root),
        tool("git_log", &json!({"query": "nonexistent_query_string_xyz"})),
    )
    .await;

    assert!(content.contains("No commits found"));
}

#[tokio::test]
async fn show_displays_commit_details() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "s.rs", "old\n", "new\n");
    git(&root, &["add", "s.rs"]);
    git(&root, &[
        "commit",
        "-m",
        "feat: update s.rs\n\nDetailed description.",
    ]);

    // Get the latest commit hash.
    let hash = git(&root, &["rev-parse", "--short", "HEAD"])
        .trim()
        .to_string();

    let content = run_ok(ctx(&root), tool("git_show", &json!({"revision": "HEAD"}))).await;

    assert!(content.contains(&hash));
    assert!(content.contains("feat: update s.rs"));
    assert!(content.contains("Detailed description."));
    assert!(content.contains("  - s.rs ("));
    assert!(content.contains("  <files>"));
}

#[tokio::test]
async fn show_bad_revision_errors() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();

    let outcome = run_outcome(
        ctx(&root),
        tool("git_show", &json!({"revision": "nonexistent_ref_xyz"})),
    )
    .await;

    assert!(
        matches!(outcome, Outcome::Error { .. }),
        "Expected error for bad revision, got {outcome:?}"
    );
}

#[tokio::test]
async fn show_refuses_a_blob_revision() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();

    let outcome = run_outcome(
        ctx(&root),
        tool("git_show", &json!({"revision": "HEAD:.gitkeep"})),
    )
    .await;

    let Outcome::Error { message, .. } = outcome else {
        panic!("expected an error, got {outcome:?}");
    };
    assert_eq!(
        message,
        "Revision `HEAD:.gitkeep` names a blob, not a commit. `git_show` shows commits only. To \
         read a file as it was at a revision, use `fs_read_file` with its `revision` argument."
    );
}

#[tokio::test]
async fn show_peels_an_annotated_tag() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    git(&root, &["tag", "-a", "v1.0", "-m", "release notes"]);
    let hash = git(&root, &["rev-parse", "HEAD"]).trim().to_owned();

    let content = run_ok(ctx(&root), tool("git_show", &json!({"revision": "v1.0"}))).await;

    assert!(
        content.starts_with(&format!("<git_show>\n  <hash>{hash}</hash>\n")),
        "{content}"
    );
    assert!(content.contains("    init\n"), "{content}");
    assert!(!content.contains("release notes"), "{content}");
}

/// Commit a source change, a rename, and two generated fixtures, under a
/// `.gitattributes` that marks `fixtures/` generated.
fn commit_with_fixtures(root: &Utf8Path) {
    fs::write(
        root.join(".gitattributes"),
        "fixtures/** linguist-generated\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("src/old name.rs"),
        "fn a() {}\nfn b() {}\nfn c() {}\n",
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "setup"]);

    git(root, &["mv", "src/old name.rs", "src/new name.rs"]);
    fs::write(
        root.join("src/new name.rs"),
        "fn a() {}\nfn b() {}\nfn c() {}\nfn d() {}\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("fixtures/nested")).unwrap();
    fs::write(root.join("fixtures/one.snap"), "1\n2\n").unwrap();
    fs::write(root.join("fixtures/nested/two.snap"), "3\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "change"]);
}

#[tokio::test]
async fn show_folds_files_gitattributes_marks_generated() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_with_fixtures(&root);

    let content = run_ok(ctx(&root), tool("git_show", &json!({"revision": "HEAD"}))).await;

    let files = content.split_once("  <files>\n").unwrap().1;
    assert_eq!(files, indoc::indoc! {"
          - fixtures/ (generated, 2 files, +3)
          - src/old name.rs => src/new name.rs (+1)
          </files>
        </git_show>"});
}

#[tokio::test]
async fn show_lists_requested_generated_files() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_with_fixtures(&root);

    let content = run_ok(
        ctx(&root),
        tool(
            "git_show",
            &json!({"revision": "HEAD", "paths": ["fixtures/"]}),
        ),
    )
    .await;

    let files = content.split_once("  <files>\n").unwrap().1;
    assert_eq!(files, indoc::indoc! {"
          - fixtures/nested/two.snap (+1)
          - fixtures/one.snap (+2)
          </files>
        </git_show>"});
}

#[tokio::test]
async fn show_says_when_no_file_changed_under_the_paths() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_with_fixtures(&root);

    let content = run_ok(
        ctx(&root),
        tool(
            "git_show",
            &json!({"revision": "HEAD", "paths": ["nowhere/"]}),
        ),
    )
    .await;

    let after_message = content.split_once("  </message>\n").unwrap().1;
    assert_eq!(
        after_message,
        "  <files>No changed files under the given paths.</files>\n</git_show>"
    );
}

/// Commit a move of the hand-maintained `testdata/x.yml` into `fixtures/`,
/// alongside a change to a generated fixture.
fn commit_move_into_fixtures(root: &Utf8Path) {
    fs::write(
        root.join(".gitattributes"),
        "fixtures/** linguist-generated\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("testdata")).unwrap();
    fs::create_dir_all(root.join("fixtures")).unwrap();
    fs::write(root.join("testdata/x.yml"), "a: 1\nb: 2\nc: 3\n").unwrap();
    fs::write(root.join("fixtures/y.snap"), "1\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "setup"]);

    git(root, &["mv", "testdata/x.yml", "fixtures/x.yml"]);
    fs::write(root.join("fixtures/y.snap"), "2\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "move"]);
}

#[tokio::test]
async fn show_lists_a_rename_out_of_a_hand_maintained_path() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_move_into_fixtures(&root);

    let content = run_ok(ctx(&root), tool("git_show", &json!({"revision": "HEAD"}))).await;

    let files = content.split_once("  <files>\n").unwrap().1;
    assert_eq!(files, indoc::indoc! {"
          - testdata/x.yml => fixtures/x.yml
          - fixtures/y.snap (generated, +1,-1)
          </files>
        </git_show>"});
}

#[tokio::test]
async fn diff_commit_keeps_a_rename_out_of_a_hand_maintained_path() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_move_into_fixtures(&root);

    let content = run_ok(
        ctx(&root),
        tool(
            "git_diff_commit",
            &json!({"revision": "HEAD", "paths": ["."]}),
        ),
    )
    .await;

    assert_eq!(
        content,
        concat!(
            "```diff\n",
            "diff --git a/testdata/x.yml b/fixtures/x.yml\n",
            "similarity index 100%\n",
            "rename from testdata/x.yml\n",
            "rename to fixtures/x.yml\n",
            "```\n",
            "\n",
            "[Omitted generated files: fixtures/y.snap (generated, 7 lines). Pass a path covering \
             only generated files to see their diff.]\n",
            "\n",
        )
    );
}

/// Leave `src.rs` in a merge conflict and change the generated
/// `fixtures/one.snap` in the working tree.
fn conflict_beside_a_fixture(root: &Utf8Path) {
    fs::write(
        root.join(".gitattributes"),
        "fixtures/** linguist-generated\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("fixtures")).unwrap();
    fs::write(root.join("fixtures/one.snap"), "1\n").unwrap();
    fs::write(root.join("src.rs"), "a\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "base"]);

    git(root, &["checkout", "-b", "other"]);
    fs::write(root.join("src.rs"), "b\n").unwrap();
    git(root, &["commit", "-am", "other"]);
    git(root, &["checkout", "-"]);
    fs::write(root.join("src.rs"), "c\n").unwrap();
    git(root, &["commit", "-am", "ours"]);

    // Exits non-zero on the conflict, which `git` would treat as a failure.
    let merge = Command::new("git")
        .args(["merge", "other"])
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "")
        .env("GIT_CONFIG_SYSTEM", "")
        .output()
        .unwrap();
    assert!(!merge.status.success(), "expected a merge conflict");

    fs::write(root.join("fixtures/one.snap"), "2\n").unwrap();
}

#[tokio::test]
async fn diff_shows_a_conflict_beside_a_folded_fixture() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    conflict_beside_a_fixture(&root);

    let content = run_ok(ctx(&root), tool("git_diff", &json!({"status": "unstaged"}))).await;

    let summary = content.split("\n\n").next().unwrap();
    assert_eq!(summary, indoc::indoc! {"
        Changed files:
          src.rs (10 lines)
          fixtures/one.snap (generated, 7 lines)"});
    assert!(content.contains("diff --cc src.rs\n"), "{content}");
}

#[tokio::test]
async fn staged_diff_shows_an_unmerged_path_beside_a_folded_fixture() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    conflict_beside_a_fixture(&root);
    git(&root, &["add", "fixtures/one.snap"]);

    let content = run_ok(ctx(&root), tool("git_diff", &json!({"status": "staged"}))).await;

    let summary = content.split("\n\n").next().unwrap();
    assert_eq!(summary, indoc::indoc! {"
        Changed files:
          fixtures/one.snap (generated, 7 lines)
          src.rs (1 lines)"});
    assert!(content.contains("* Unmerged path src.rs"), "{content}");
}

#[tokio::test]
async fn status_with_paths_matching_nothing_does_not_claim_a_clean_tree() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("lib.rs"), "dirty\n").unwrap();

    let content = run_ok(ctx(&root), tool("git_status", &json!({"paths": ["docs/"]}))).await;

    assert_eq!(content, "No changes under the given paths.");
}

#[tokio::test]
async fn status_folds_files_gitattributes_marks_generated() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(
        root.join(".gitattributes"),
        "fixtures/** linguist-generated\n",
    )
    .unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "attributes"]);
    fs::create_dir_all(root.join("fixtures")).unwrap();
    fs::write(root.join("fixtures/one.snap"), "1\n").unwrap();
    fs::write(root.join("fixtures/two.snap"), "2\n").unwrap();
    fs::write(root.join("lib.rs"), "new\n").unwrap();

    let content = run_ok(ctx(&root), tool("git_status", &json!({}))).await;

    assert_eq!(content, indoc::indoc! {"
        <git_status>
        - fixtures/ (generated, 2 files, untracked)
        - lib.rs (untracked)
        </git_status>"});
}

#[tokio::test]
async fn diff_folds_files_gitattributes_marks_generated() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(
        root.join(".gitattributes"),
        "fixtures/** linguist-generated\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("fixtures")).unwrap();
    fs::write(root.join("fixtures/one.snap"), "1\n").unwrap();
    fs::write(root.join("fixtures/two.snap"), "2\n").unwrap();
    fs::write(root.join("lib.rs"), "old\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "setup"]);
    fs::write(root.join("fixtures/one.snap"), "1\n1\n").unwrap();
    fs::write(root.join("fixtures/two.snap"), "2\n2\n").unwrap();
    fs::write(root.join("lib.rs"), "new\n").unwrap();

    let content = run_ok(ctx(&root), tool("git_diff", &json!({"status": "unstaged"}))).await;

    let summary = content.split("\n\n").next().unwrap();
    assert_eq!(summary, indoc::indoc! {"
        Changed files:
          fixtures/ (generated, 2 files, 14 lines)
          lib.rs (7 lines)"});
    assert!(!content.contains("one.snap b/"), "{content}");
}

#[tokio::test]
async fn diff_commit_shows_file_diff() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "d.rs", "old\n", "new\n");
    git(&root, &["add", "d.rs"]);
    git(&root, &["commit", "-m", "change d"]);

    let content = run_ok(
        ctx(&root),
        tool(
            "git_diff_commit",
            &json!({"revision": "HEAD", "paths": ["d.rs"]}),
        ),
    )
    .await;

    assert!(content.contains("-old"));
    assert!(content.contains("+new"));
}

#[tokio::test]
async fn diff_commit_excludes_unrequested_files() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("a.rs"), "a_old\n").unwrap();
    fs::write(root.join("b.rs"), "b_old\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "add both"]);

    fs::write(root.join("a.rs"), "a_new\n").unwrap();
    fs::write(root.join("b.rs"), "b_new\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "change both"]);

    // Only request diff for a.rs.
    let content = run_ok(
        ctx(&root),
        tool(
            "git_diff_commit",
            &json!({"revision": "HEAD", "paths": ["a.rs"]}),
        ),
    )
    .await;

    assert!(content.contains("a_new") || content.contains("a_old"));
    assert!(!content.contains("b_new") && !content.contains("b_old"));
}

#[tokio::test]
async fn diff_commit_with_pattern() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    // Create a file with enough content to have interesting grep results.
    let original = (0..20)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let modified = original
        .replace("line 5", "CHANGED_5")
        .replace("line 15", "CHANGED_15");

    fs::write(root.join("g.rs"), &original).unwrap();
    git(&root, &["add", "g.rs"]);
    git(&root, &["commit", "-m", "add g.rs"]);

    fs::write(root.join("g.rs"), &modified).unwrap();
    git(&root, &["add", "g.rs"]);
    git(&root, &["commit", "-m", "modify g.rs"]);

    let content = run_ok(
        ctx(&root),
        tool(
            "git_diff_commit",
            &json!({"revision": "HEAD", "paths": ["g.rs"], "pattern": "CHANGED_5", "context": 1}),
        ),
    )
    .await;

    assert!(content.contains("CHANGED_5"));
    // With context=1, CHANGED_15 should not appear (they're far apart).
    assert!(!content.contains("CHANGED_15"));
}

#[tokio::test]
async fn diff_commit_no_match_for_path() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "exists.rs", "old\n", "new\n");
    git(&root, &["add", "exists.rs"]);
    git(&root, &["commit", "-m", "change"]);

    let content = run_ok(
        ctx(&root),
        tool(
            "git_diff_commit",
            &json!({"revision": "HEAD", "paths": ["nonexistent.rs"]}),
        ),
    )
    .await;

    assert!(content.contains("No diff found"));
}

#[tokio::test]
async fn staged_diff_with_new_deleted_and_modified_paths() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();

    // Seed two files: one we'll delete, one we'll modify.
    fs::write(root.join("delete_me.rs"), "to be deleted\n").unwrap();
    fs::write(root.join("modify_me.rs"), "before\n").unwrap();
    git(&root, &["add", "delete_me.rs", "modify_me.rs"]);
    git(&root, &["commit", "-m", "seed"]);

    // Stage a new file, the deletion, and the modification together.
    fs::write(root.join("new_file.rs"), "brand new content\n").unwrap();
    fs::remove_file(root.join("delete_me.rs")).unwrap();
    fs::write(root.join("modify_me.rs"), "after\n").unwrap();
    git(&root, &[
        "add",
        "--all",
        "new_file.rs",
        "delete_me.rs",
        "modify_me.rs",
    ]);

    // Without the `--` separator git aborts with
    //   fatal: delete_me.rs: no such path in the working tree.
    // and `git_diff` would previously swallow that as "No changes.".
    let content = run_ok(
        ctx(&root),
        tool(
            "git_diff",
            &json!({
                "paths": ["new_file.rs", "delete_me.rs", "modify_me.rs"],
                "status": "staged",
            }),
        ),
    )
    .await;

    assert!(
        content.contains("new_file.rs"),
        "missing new_file.rs in: {content}"
    );
    assert!(
        content.contains("delete_me.rs"),
        "missing delete_me.rs in: {content}"
    );
    assert!(
        content.contains("modify_me.rs"),
        "missing modify_me.rs in: {content}"
    );
}

#[tokio::test]
async fn staged_diff_with_non_utf8_bytes_is_not_swallowed() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();

    // A file with a high byte (0xe9) but no NUL: git treats it as text and
    // emits the raw byte in the diff, which is invalid UTF-8. The whole diff
    // capture must survive that (lossily) rather than being discarded.
    fs::write(root.join("latin1.txt"), b"caf\xe9\n").unwrap();
    git(&root, &["add", "latin1.txt"]);

    let content = run_ok(ctx(&root), tool("git_diff", &json!({"status": "staged"}))).await;

    assert_ne!(
        content, "No changes.",
        "diff with non-UTF-8 bytes was swallowed as \"No changes.\""
    );
    assert!(
        content.contains("latin1.txt"),
        "missing latin1.txt in: {content}"
    );
}

#[tokio::test]
async fn diff_surfaces_git_errors_instead_of_swallowing_them() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();

    // Point GIT_DIR at a path that does not exist; git will exit non-zero
    // with a complaint on stderr. The tool must surface that, not silently
    // report "No changes.".
    let mut options = git_options();
    options
        .get_mut("env")
        .and_then(Value::as_object_mut)
        .unwrap()
        .insert(
            "GIT_DIR".to_string(),
            json!("/definitely/not/a/real/git/dir/jp_test"),
        );

    let t = Tool {
        name: "git_diff".to_string(),
        arguments: json!({"status": "unstaged"}).as_object().unwrap().clone(),
        answers: Map::new(),
        options,
    };

    let outcome = tools::run(ctx(&root), t).await.unwrap();

    assert!(
        matches!(outcome, Outcome::Error { .. }),
        "expected error outcome, got {outcome:?}"
    );
}

#[tokio::test]
async fn diff_file_rejects_empty_paths() {
    // The empty-paths guard short-circuits before any git invocation, so
    // this test does not need an initialized repo (or even git installed).
    let dir = camino_tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();

    // `paths: []` deserializes successfully into `OneOrMany::Many(vec![])`.
    // The tool must reject it instead of silently running git without a
    // pathspec, which would dump the entire working-tree diff.
    let outcome = tools::run(
        ctx(&root),
        tool("git_diff_file", &json!({"status": "unstaged", "paths": []})),
    )
    .await
    .unwrap();

    assert!(
        matches!(outcome, Outcome::Error { .. }),
        "expected error outcome, got {outcome:?}"
    );
}

#[tokio::test]
async fn diff_commit_rejects_empty_paths() {
    // Mirror of `diff_file_rejects_empty_paths`. Without this guard,
    // `git show <rev> --` with no pathspec would dump the entire commit
    // diff, defeating the drill-down purpose of `paths`. The new
    // `start_line`/`end_line` paging would then let the model inspect a
    // specific region of that unbounded dump — making this guard a
    // prerequisite for the paging feature, not just a parity fix.
    let dir = camino_tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();

    let outcome = tools::run(
        ctx(&root),
        tool("git_diff_commit", &json!({"revision": "HEAD", "paths": []})),
    )
    .await
    .unwrap();

    assert!(
        matches!(outcome, Outcome::Error { .. }),
        "expected error outcome, got {outcome:?}"
    );
}

#[tokio::test]
async fn staged_diff_excludes_intent_to_add_files() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();

    // Also stage a real change so we can verify the diff isn't just empty.
    commit_then_modify(&root, "tracked.rs", "old\n", "new\n");
    git(&root, &["add", "tracked.rs"]);

    // Create an untracked file and mark it intent-to-add.
    fs::write(root.join("ita.rs"), "intent to add content\n").unwrap();
    git(&root, &["add", "--intent-to-add", "ita.rs"]);

    let content = run_ok(ctx(&root), tool("git_diff", &json!({"status": "staged"}))).await;

    // The real staged change must be present.
    assert!(
        content.contains("tracked.rs"),
        "staged diff should contain the genuinely staged file"
    );

    // The intent-to-add file must NOT appear in staged output.
    assert!(
        !content.contains("ita.rs"),
        "staged diff must not contain intent-to-add file, got: {content}"
    );
}

#[tokio::test]
async fn sequential_staging_across_tools() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "mix.rs", "a\nb\nc\nd\ne\n", "A\nB\nc\nd\nE\n");

    // Hunk 0: a→A, b→B (adjacent, single hunk)
    // Hunk 1: e→E
    // Stage hunk 1 fully via git_stage_patch. Capture hunk 0's ID up
    // front: with content-addressed IDs it stays valid after staging
    // hunk 1, which is part of the point.
    let ids = patch_ids(&root, "mix.rs").await;
    let hunk_0_id = ids[0].clone();
    run_ok(
        ctx(&root),
        tool_with_answers(
            "git_stage_patch",
            &json!({"patches": [{"path": "mix.rs", "ids": [&ids[1]]}]}),
            &json!({"stage_changes": true}),
        ),
    )
    .await;

    assert_eq!(staged_content(&root, "mix.rs"), "a\nb\nc\nd\nE\n");

    // Now stage only the 'a→A' part of hunk 0 via git_stage_patch_lines.
    // The pre-staging ID is still valid because IDs are content-addressed
    // and hunk 0 itself was untouched by the previous operation.
    // [0] -a [1] -b [2] +A [3] +B — select [0, 2] for just the a→A change.
    run_ok(
        ctx(&root),
        tool(
            "git_stage_patch_lines",
            &json!({"path": "mix.rs", "patch_id": &hunk_0_id, "lines": [0, 2]}),
        ),
    )
    .await;

    assert_eq!(staged_content(&root, "mix.rs"), "A\nb\nc\nd\nE\n");
}

#[tokio::test]
async fn stage_patch_addition_with_unrelated_unstaged_removal() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    let original = lines_1_to_20();
    let modified: String = {
        let mut lines: Vec<String> = original.lines().map(String::from).collect();
        for _ in 0..9 {
            lines.remove(2);
        }
        lines.insert(9, "INSERTED".to_string());
        lines.join("\n") + "\n"
    };

    fs::write(root.join("sp.rs"), &original).unwrap();
    git(&root, &["add", "sp.rs"]);
    git(&root, &["commit", "-m", "init sp"]);
    fs::write(root.join("sp.rs"), &modified).unwrap();

    let ids = patch_ids(&root, "sp.rs").await;
    assert_eq!(ids.len(), 2, "expected 2 hunks, got {}", ids.len());

    // Stage only the addition hunk (the second one).
    run_ok(
        ctx(&root),
        tool_with_answers(
            "git_stage_patch",
            &json!({"patches": [{"path": "sp.rs", "ids": [&ids[1]]}]}),
            &json!({"stage_changes": true}),
        ),
    )
    .await;

    let expected: String = {
        let mut lines: Vec<String> = original.lines().map(String::from).collect();
        lines.insert(18, "INSERTED".to_string());
        lines.join("\n") + "\n"
    };
    assert_eq!(staged_content(&root, "sp.rs"), expected);
}

#[tokio::test]
async fn stage_patch_lines_addition_with_unrelated_unstaged_removal() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();

    // Original file: 20 lines.
    let original = lines_1_to_20();

    // Working tree: remove lines 3-11 (9 lines) AND insert "INSERTED" after
    // old line 18. Two distant unstaged hunks in a single file.
    let modified: String = {
        let mut lines: Vec<String> = original.lines().map(String::from).collect();
        for _ in 0..9 {
            lines.remove(2);
        }
        // After removals: indices 0..=10 hold line1, line2, line12..line20.
        // Old line 18 is now at index 8. Insert "INSERTED" right after it.
        lines.insert(9, "INSERTED".to_string());
        lines.join("\n") + "\n"
    };

    fs::write(root.join("two_hunk.rs"), &original).unwrap();
    git(&root, &["add", "two_hunk.rs"]);
    git(&root, &["commit", "-m", "init two_hunk"]);
    fs::write(root.join("two_hunk.rs"), &modified).unwrap();

    // Expect two distinct hunks in the listing.
    let ids = patch_ids(&root, "two_hunk.rs").await;
    assert_eq!(ids.len(), 2, "expected 2 hunks, got {}", ids.len());

    // Stage just the insertion hunk's only line.
    run_ok(
        ctx(&root),
        tool(
            "git_stage_patch_lines",
            &json!({"path": "two_hunk.rs", "patch_id": &ids[1], "lines": [0]}),
        ),
    )
    .await;

    // The index should match HEAD plus exactly one inserted line after
    // old line 18 — the unrelated removal must remain unstaged.
    let expected: String = {
        let mut lines: Vec<String> = original.lines().map(String::from).collect();
        lines.insert(18, "INSERTED".to_string());
        lines.join("\n") + "\n"
    };
    assert_eq!(staged_content(&root, "two_hunk.rs"), expected);
}

#[tokio::test]
async fn stage_patch_multiple_files_single_call() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    commit_then_modify(&root, "a.rs", "old_a\n", "new_a\n");
    commit_then_modify(&root, "b.rs", "old_b\n", "new_b\n");

    let a_ids = patch_ids(&root, "a.rs").await;
    let b_ids = patch_ids(&root, "b.rs").await;
    run_ok(
        ctx(&root),
        tool_with_answers(
            "git_stage_patch",
            &json!({"patches": [
                {"path": "a.rs", "ids": [&a_ids[0]]},
                {"path": "b.rs", "ids": [&b_ids[0]]}
            ]}),
            &json!({"stage_changes": true}),
        ),
    )
    .await;

    assert_eq!(staged_content(&root, "a.rs"), "new_a\n");
    assert_eq!(staged_content(&root, "b.rs"), "new_b\n");
}

#[tokio::test]
async fn blame_working_tree() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("blame.rs"), "fn one() {}\nfn two() {}\n").unwrap();
    git(&root, &["add", "blame.rs"]);
    git(&root, &["commit", "-m", "add blame.rs"]);

    let content = run_ok(
        ctx(&root),
        tool(
            "git_blame",
            &json!({"path": "blame.rs", "start_line": 1, "end_line": 2}),
        ),
    )
    .await;

    assert!(content.contains("<git_blame>"));
    assert!(content.contains("<revision>working tree</revision>"));
    assert!(content.contains("fn one() {}"));
    assert!(content.contains("fn two() {}"));
}

#[tokio::test]
async fn blame_at_revision() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("blame.rs"), "fn one() {}\nfn two() {}\n").unwrap();
    git(&root, &["add", "blame.rs"]);
    git(&root, &["commit", "-m", "add blame.rs"]);

    // Regression: an explicit revision alongside a path used to fail with
    // `fatal: bad revision '<path>'`, because `git blame` mishandles the
    // `--end-of-options <rev> -- <path>` form and shuffled the path into the
    // revision slot. The tool now resolves the revision to a SHA up front.
    let content = run_ok(
        ctx(&root),
        tool(
            "git_blame",
            &json!({
                "path": "blame.rs",
                "start_line": 1,
                "end_line": 2,
                "revision": "HEAD",
            }),
        ),
    )
    .await;

    assert!(content.contains("<git_blame>"));
    // The original ref is preserved in the output, not the resolved SHA.
    assert!(content.contains("<revision>HEAD</revision>"));
    assert!(content.contains("fn one() {}"));
    assert!(content.contains("fn two() {}"));
}

#[tokio::test]
async fn blame_bad_revision_errors() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("blame.rs"), "fn one() {}\n").unwrap();
    git(&root, &["add", "blame.rs"]);
    git(&root, &["commit", "-m", "add blame.rs"]);

    let outcome = run_outcome(
        ctx(&root),
        tool(
            "git_blame",
            &json!({
                "path": "blame.rs",
                "start_line": 1,
                "end_line": 1,
                "revision": "nonexistent_ref_xyz",
            }),
        ),
    )
    .await;

    assert!(
        matches!(outcome, Outcome::Error { .. }),
        "expected error for bad revision, got {outcome:?}"
    );
}

/// A read tool with `revision` enabled, isolated from host git config.
fn fs_tool(name: &str, arguments: &Value) -> Tool {
    let mut t = tool(name, arguments);
    t.options.insert("allow_revision".to_owned(), json!(true));
    t
}

/// A repository whose `HEAD~1` holds `old.rs` and `lib.rs` at its first
/// version, and whose `HEAD` deletes `old.rs`, adds `new.rs`, and rewrites
/// `lib.rs`.
/// The working tree has a third, uncommitted `lib.rs`.
fn history_repo() -> (Utf8TempDir, Utf8PathBuf) {
    let (dir, root) = init_repo();

    fs::write(root.join("old.rs"), "fn old() {}\n").unwrap();
    fs::write(root.join("lib.rs"), "fn first() {}\nfn shared() {}\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "first"]);

    fs::remove_file(root.join("old.rs")).unwrap();
    fs::write(root.join("new.rs"), "fn new() {}\n").unwrap();
    fs::write(root.join("lib.rs"), "fn second() {}\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-m", "second"]);

    fs::write(root.join("lib.rs"), "fn uncommitted() {}\n").unwrap();

    (dir, root)
}

#[tokio::test]
async fn read_file_at_a_revision_reads_the_committed_contents() {
    if !has_git() {
        return;
    }

    let (_dir, root) = history_repo();

    let content = run_ok(
        ctx(&root),
        fs_tool(
            "fs_read_file",
            &json!({"path": "lib.rs", "revision": "HEAD~1", "start_line": 2}),
        ),
    )
    .await;

    assert_eq!(content, "```rs\n2: fn shared() {}\n3: \n```\n");
}

#[tokio::test]
async fn read_file_at_a_revision_reads_several_ranges() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("abc.txt"), "a\nb\nc\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "abc"]);
    fs::write(root.join("abc.txt"), "x\n").unwrap();

    let content = run_ok(
        ctx(&root),
        fs_tool(
            "fs_read_file",
            &json!({
                "path": "abc.txt",
                "revision": "HEAD",
                "ranges": [{"start_line": 1, "end_line": 1}, {"start_line": 3, "end_line": 3}],
            }),
        ),
    )
    .await;

    assert_eq!(
        content,
        "```txt\n1: a\n... (skipped to line #3) ...\n3: c\n... (truncated after line #3) \
         ...\n```\n"
    );
}

#[tokio::test]
async fn read_file_at_a_commit_message_search_reads_that_commit() {
    if !has_git() {
        return;
    }

    let (_dir, root) = history_repo();

    let content = run_ok(
        ctx(&root),
        fs_tool(
            "fs_read_file",
            &json!({"path": "lib.rs", "revision": ":/first"}),
        ),
    )
    .await;

    assert_eq!(
        content,
        "```rs\n1: fn first() {}\n2: fn shared() {}\n3: \n```\n"
    );
}

#[tokio::test]
async fn read_file_at_a_revision_reads_a_file_deleted_since() {
    if !has_git() {
        return;
    }

    let (_dir, root) = history_repo();

    let content = run_ok(
        ctx(&root),
        fs_tool(
            "fs_read_file",
            &json!({"path": "old.rs", "revision": "HEAD~1"}),
        ),
    )
    .await;

    assert_eq!(content, "```rs\n1: fn old() {}\n2: \n```\n");
}

#[tokio::test]
async fn read_file_at_a_revision_reports_a_missing_file() {
    if !has_git() {
        return;
    }

    let (_dir, root) = history_repo();

    let outcome = run_outcome(
        ctx(&root),
        fs_tool(
            "fs_read_file",
            &json!({"path": "new.rs", "revision": "HEAD~1"}),
        ),
    )
    .await;

    let Outcome::Error { message, .. } = outcome else {
        panic!("expected an error, got {outcome:?}");
    };
    assert_eq!(message, "File not found at revision `HEAD~1`.");
}

#[tokio::test]
async fn read_file_at_a_non_commit_revision_is_refused() {
    if !has_git() {
        return;
    }

    let (_dir, root) = history_repo();

    let outcome = run_outcome(
        ctx(&root),
        fs_tool(
            "fs_read_file",
            &json!({"path": "lib.rs", "revision": "HEAD:lib.rs"}),
        ),
    )
    .await;

    let Outcome::Error { message, .. } = outcome else {
        panic!("expected an error, got {outcome:?}");
    };
    assert_eq!(message, "Revision `HEAD:lib.rs` does not name a commit.");
}

#[tokio::test]
async fn read_file_refuses_a_revision_unless_enabled() {
    if !has_git() {
        return;
    }

    let (_dir, root) = history_repo();

    let outcome = run_outcome(
        ctx(&root),
        tool(
            "fs_read_file",
            &json!({"path": "lib.rs", "revision": "HEAD~1"}),
        ),
    )
    .await;

    let Outcome::Error { message, .. } = outcome else {
        panic!("expected an error, got {outcome:?}");
    };
    assert_eq!(
        message,
        "Reading at a revision is disabled for this tool. Retry without `revision`, or ask the \
         user to set `options.allow_revision = true` in the tool's configuration."
    );
}

#[tokio::test]
async fn read_file_with_an_empty_revision_reads_the_working_tree() {
    if !has_git() {
        return;
    }

    let (_dir, root) = history_repo();

    let content = run_ok(
        ctx(&root),
        tool("fs_read_file", &json!({"path": "lib.rs", "revision": ""})),
    )
    .await;

    assert_eq!(content, "```rs\n1: fn uncommitted() {}\n2: \n```\n");
}

#[tokio::test]
async fn read_file_at_a_revision_honors_a_deny_rule() {
    if !has_git() {
        return;
    }

    let (_dir, root) = history_repo();
    let mut ctx = ctx(&root);
    ctx.access = Some(AccessPolicy {
        fs: vec![
            FsRule::new("").with_read(true),
            FsRule::new("old.rs").with_read(false),
        ],
        ..AccessPolicy::default()
    });

    let outcome = run_outcome(
        ctx,
        fs_tool(
            "fs_read_file",
            &json!({"path": "old.rs", "revision": "HEAD~1"}),
        ),
    )
    .await;

    let Outcome::Error { message, .. } = outcome else {
        panic!("expected a refusal, got {outcome:?}");
    };
    assert_eq!(
        message,
        "Access denied: cannot read 'old.rs'. Paths granting read: [.]. If required, ask the user \
         for explicit access."
    );
}

#[tokio::test]
async fn list_files_at_a_revision_lists_tracked_files() {
    if !has_git() {
        return;
    }

    let (_dir, root) = history_repo();

    let content = run_ok(
        ctx(&root),
        fs_tool(
            "fs_list_files",
            &json!({"extensions": ["rs"], "revision": "HEAD~1"}),
        ),
    )
    .await;

    // `.gitkeep` has no extension, which an extension filter lets through.
    assert_eq!(
        content,
        "<results>\n- .gitkeep\n- lib.rs\n- old.rs\n</results>"
    );
}

#[tokio::test]
async fn list_files_at_a_revision_is_relative_to_a_workspace_inside_the_repository() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::create_dir(root.join("ws")).unwrap();
    fs::write(root.join("ws/inner.rs"), "").unwrap();
    fs::write(root.join("outer.rs"), "").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "nested"]);

    let content = run_ok(
        ctx(&root.join("ws")),
        fs_tool("fs_list_files", &json!({"revision": "HEAD"})),
    )
    .await;

    assert_eq!(content, "<results>\n- inner.rs\n</results>");
}

#[tokio::test]
async fn grep_user_docs_at_a_revision_searches_only_the_committed_docs() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::create_dir(root.join("docs")).unwrap();
    fs::write(root.join("docs/guide.md"), "needle then\n").unwrap();
    fs::write(root.join("docs/theme.css"), "needle\n").unwrap();
    fs::write(root.join("README.md"), "needle\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "docs"]);
    fs::write(root.join("docs/guide.md"), "needle now\n").unwrap();

    let content = run_ok(
        ctx(&root),
        fs_tool(
            "fs_grep_user_docs",
            &json!({"pattern": "needle", "revision": "HEAD"}),
        ),
    )
    .await;

    assert_eq!(content, "docs/guide.md (1 matches)\n1:needle then\n");
}

#[tokio::test]
async fn grep_files_at_a_revision_skips_tracked_files_the_ignore_rules_exclude() {
    if !has_git() {
        return;
    }

    // The shape of this repository's `.ignore`: a whitelist that excludes
    // committed conversations inside a whitelisted tree.
    let (_dir, root) = init_repo();
    fs::write(
        root.join(".ignore"),
        "*\n!/*\n!.jp/\n!.jp/**\n.jp/conversations/\n",
    )
    .unwrap();
    fs::create_dir_all(root.join(".jp/conversations/x")).unwrap();
    fs::write(root.join(".jp/conversations/x/events.json"), "needle\n").unwrap();
    fs::write(root.join("lib.rs"), "needle\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "conversation"]);

    let unscoped = run_ok(
        ctx(&root),
        fs_tool(
            "fs_grep_files",
            &json!({"pattern": "needle", "revision": "HEAD"}),
        ),
    )
    .await;
    assert_eq!(unscoped, "lib.rs (1 matches)\n1:needle\n");

    let named = run_ok(
        ctx(&root),
        fs_tool(
            "fs_grep_files",
            &json!({"pattern": "needle", "revision": "HEAD", "paths": [".jp/conversations"]}),
        ),
    )
    .await;
    assert_eq!(
        named,
        ".jp/conversations/x/events.json (1 matches)\n1:needle\n"
    );
}

#[tokio::test]
async fn grep_files_at_a_revision_searches_the_committed_contents() {
    if !has_git() {
        return;
    }

    let (_dir, root) = history_repo();

    let content = run_ok(
        ctx(&root),
        fs_tool(
            "fs_grep_files",
            &json!({"pattern": "fn \\w+", "revision": "HEAD~1"}),
        ),
    )
    .await;

    assert_eq!(
        content,
        "lib.rs (2 matches)\n1:fn first() {}\n2:fn shared() {}\nold.rs (1 matches)\n1:fn old() \
         {}\n"
    );
}

/// A committed workspace whose working tree matches `HEAD`.
///
/// Its `.ignore` excludes `build/` and `*.log`, and a file matching each is
/// committed.
fn parity_repo() -> (Utf8TempDir, Utf8PathBuf) {
    let (dir, root) = init_repo();

    for (path, contents) in [
        (".ignore", "build/\n*.log\n"),
        ("build/out.txt", "needle\n"),
        ("debug.log", "needle\n"),
        ("docs-old/other.md", "needle\n"),
        ("docs/guide.md", "needle\n"),
        ("docs/theme.css", "needle\n"),
        ("notes", "needle\n"),
        ("secret/key.txt", "needle\n"),
        ("src/lib.rs", "one\nneedle\nthree\n"),
        ("src/lib.rs.orig", "needle\n"),
    ] {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    // Forced, so a contributor's own git excludes file cannot leave one out.
    git(&root, &["add", "--force", "."]);
    git(&root, &["commit", "-m", "fixture"]);

    (dir, root)
}

/// An access policy that grants reading everything but `secret`.
fn without_secret() -> AccessPolicy {
    AccessPolicy {
        fs: vec![
            FsRule::new("").with_read(true),
            FsRule::new("secret").with_read(false),
        ],
        ..AccessPolicy::default()
    }
}

/// What a tool run printed: its content, its error message, or its failure.
fn printed<E: std::fmt::Display>(result: Result<Outcome, E>) -> String {
    match result {
        Ok(Outcome::Success { content }) => content,
        Ok(Outcome::Error { message, .. }) => message,
        Ok(other) => panic!("unexpected outcome: {other:?}"),
        Err(error) => error.to_string(),
    }
}

/// Run a read tool against the working tree and against `HEAD`, returning what
/// each printed.
///
/// `.git/` is suppressed on top of `suppress`, as the tools' configuration
/// does: the working tree holds it and a commit does not.
///
/// The working tree prints native path separators, so its output is normalized
/// to `/`.
/// No fixture file contains a backslash.
async fn in_both(
    root: &Utf8Path,
    access: Option<&AccessPolicy>,
    suppress: &[&str],
    name: &str,
    arguments: &Value,
) -> (String, String) {
    let mut suppress = suppress.to_vec();
    suppress.push(".git/");

    let mut worktree = fs_tool(name, arguments);
    worktree
        .options
        .insert("suppress".to_owned(), json!(suppress));

    let mut at_head = fs_tool(name, arguments);
    at_head
        .arguments
        .insert("revision".to_owned(), json!("HEAD"));
    at_head
        .options
        .insert("suppress".to_owned(), json!(suppress));

    let context = || {
        let mut ctx = ctx(root);
        ctx.access = access.cloned();
        ctx
    };

    (
        printed(tools::run(context(), worktree).await).replace('\\', "/"),
        printed(tools::run(context(), at_head).await),
    )
}

#[tokio::test]
async fn a_revision_lists_what_a_clean_working_tree_lists() {
    if !has_git() {
        return;
    }

    let (_dir, root) = parity_repo();

    let (worktree, at_head) = in_both(&root, None, &[], "fs_list_files", &json!({})).await;

    // `build/out.txt` and `debug.log` are committed, and `.ignore` excludes
    // them from an unscoped listing.
    assert_eq!(
        worktree,
        "<results>\n- .gitkeep\n- .ignore\n- docs-old/other.md\n- docs/guide.md\n- \
         docs/theme.css\n- notes\n- secret/key.txt\n- src/lib.rs\n- src/lib.rs.orig\n</results>"
    );
    assert_eq!(at_head, worktree);
}

#[tokio::test]
async fn a_revision_scopes_a_prefix_as_the_working_tree_does() {
    if !has_git() {
        return;
    }

    let (_dir, root) = parity_repo();

    // A directory selects what is under it, not a sibling sharing its name.
    let (worktree, at_head) = in_both(
        &root,
        None,
        &[],
        "fs_list_files",
        &json!({"prefixes": ["docs"]}),
    )
    .await;
    assert_eq!(
        worktree,
        "<results>\n- docs/guide.md\n- docs/theme.css\n</results>"
    );
    assert_eq!(at_head, worktree);

    // A file selects itself, not a sibling sharing its name.
    let (worktree, at_head) = in_both(
        &root,
        None,
        &[],
        "fs_list_files",
        &json!({"prefixes": ["src/lib.rs"]}),
    )
    .await;
    assert_eq!(worktree, "<results>\n- src/lib.rs\n</results>");
    assert_eq!(at_head, worktree);

    // A path naming neither selects every path starting with it.
    let (worktree, at_head) = in_both(
        &root,
        None,
        &[],
        "fs_list_files",
        &json!({"prefixes": ["src/li"]}),
    )
    .await;
    assert_eq!(
        worktree,
        "<results>\n- src/lib.rs\n- src/lib.rs.orig\n</results>"
    );
    assert_eq!(at_head, worktree);
}

#[tokio::test]
async fn a_revision_filters_by_extension_as_the_working_tree_does() {
    if !has_git() {
        return;
    }

    let (_dir, root) = parity_repo();

    let (worktree, at_head) = in_both(
        &root,
        None,
        &[],
        "fs_list_files",
        &json!({"extensions": ["md"]}),
    )
    .await;

    // A file without an extension passes an extension filter.
    assert_eq!(
        worktree,
        "<results>\n- .gitkeep\n- .ignore\n- docs-old/other.md\n- docs/guide.md\n- \
         notes\n</results>"
    );
    assert_eq!(at_head, worktree);
}

#[tokio::test]
async fn a_revision_lists_a_named_ignored_path_as_the_working_tree_does() {
    if !has_git() {
        return;
    }

    let (_dir, root) = parity_repo();

    let (worktree, at_head) = in_both(
        &root,
        None,
        &[],
        "fs_list_files",
        &json!({"prefixes": ["build"]}),
    )
    .await;
    assert_eq!(worktree, "<results>\n- build/out.txt\n</results>");
    assert_eq!(at_head, worktree);

    let (worktree, at_head) = in_both(
        &root,
        None,
        &[],
        "fs_list_files",
        &json!({"prefixes": ["debug.log"]}),
    )
    .await;
    assert_eq!(worktree, "<results>\n- debug.log\n</results>");
    assert_eq!(at_head, worktree);
}

#[tokio::test]
async fn a_revision_suppresses_paths_as_the_working_tree_does() {
    if !has_git() {
        return;
    }

    let (_dir, root) = parity_repo();

    let (worktree, at_head) = in_both(&root, None, &["secret/"], "fs_list_files", &json!({})).await;
    assert_eq!(
        worktree,
        "<results>\n- .gitkeep\n- .ignore\n- docs-old/other.md\n- docs/guide.md\n- \
         docs/theme.css\n- notes\n- src/lib.rs\n- src/lib.rs.orig\n</results>"
    );
    assert_eq!(at_head, worktree);

    let (worktree, at_head) = in_both(
        &root,
        None,
        &["secret/"],
        "fs_list_files",
        &json!({"prefixes": ["secret", "src"]}),
    )
    .await;
    assert_eq!(
        worktree,
        "<results>\n- src/lib.rs\n- src/lib.rs.orig\n</results>\n\nNote: 'secret' is suppressed \
         from this tool's results. If you need it, ask the user to provide it."
    );
    assert_eq!(at_head, worktree);
}

#[tokio::test]
async fn a_revision_withholds_denied_paths_as_the_working_tree_does() {
    if !has_git() {
        return;
    }

    let (_dir, root) = parity_repo();
    let policy = without_secret();

    let (worktree, at_head) = in_both(&root, Some(&policy), &[], "fs_list_files", &json!({})).await;
    assert_eq!(
        worktree,
        "<results>\n- .gitkeep\n- .ignore\n- docs-old/other.md\n- docs/guide.md\n- \
         docs/theme.css\n- notes\n- src/lib.rs\n- src/lib.rs.orig\n</results>"
    );
    assert_eq!(at_head, worktree);

    let (worktree, at_head) = in_both(
        &root,
        Some(&policy),
        &[],
        "fs_list_files",
        &json!({"prefixes": ["secret"]}),
    )
    .await;
    assert_eq!(
        worktree,
        "No files found.\n\nNote: 'secret' is not readable by this tool and was skipped. If you \
         need it, ask the user to provide it."
    );
    assert_eq!(at_head, worktree);
}

#[tokio::test]
async fn a_revision_refuses_a_path_outside_the_workspace_as_the_working_tree_does() {
    if !has_git() {
        return;
    }

    let (_dir, root) = parity_repo();

    let (worktree, at_head) = in_both(
        &root,
        None,
        &[],
        "fs_list_files",
        &json!({"prefixes": ["../outside"]}),
    )
    .await;
    assert_eq!(worktree, "Path must not escape the workspace root.");
    assert_eq!(at_head, worktree);

    let (worktree, at_head) = in_both(
        &root,
        None,
        &[],
        "fs_list_files",
        &json!({"prefixes": ["/etc"]}),
    )
    .await;
    assert_eq!(worktree, "Path must be relative.");
    assert_eq!(at_head, worktree);

    let (worktree, at_head) = in_both(
        &root,
        None,
        &[],
        "fs_read_file",
        &json!({"path": "../outside"}),
    )
    .await;
    assert_eq!(worktree, "Path must not escape the workspace root.");
    assert_eq!(at_head, worktree);
}

#[tokio::test]
async fn a_revision_reads_a_file_as_the_working_tree_does() {
    if !has_git() {
        return;
    }

    let (_dir, root) = parity_repo();

    let (worktree, at_head) = in_both(
        &root,
        None,
        &[],
        "fs_read_file",
        &json!({"path": "src/lib.rs", "start_line": 2, "end_line": 2}),
    )
    .await;

    assert_eq!(
        worktree,
        "```rs\n2: needle\n... (truncated after line #2) ...\n```\n"
    );
    assert_eq!(at_head, worktree);
}

#[tokio::test]
async fn a_revision_names_itself_when_a_path_is_not_a_file() {
    if !has_git() {
        return;
    }

    let (_dir, root) = parity_repo();

    let (worktree, at_head) = in_both(
        &root,
        None,
        &[],
        "fs_read_file",
        &json!({"path": "src/missing.rs"}),
    )
    .await;
    assert_eq!(worktree, "File not found.");
    assert_eq!(at_head, "File not found at revision `HEAD`.");

    let (worktree, at_head) =
        in_both(&root, None, &[], "fs_read_file", &json!({"path": "src"})).await;
    assert_eq!(worktree, "Path is not a file.");
    assert_eq!(at_head, "Path is not a file at revision `HEAD`.");
}

#[tokio::test]
async fn a_revision_refuses_a_suppressed_file_as_the_working_tree_does() {
    if !has_git() {
        return;
    }

    let (_dir, root) = parity_repo();

    let (worktree, at_head) = in_both(
        &root,
        None,
        &["secret/"],
        "fs_read_file",
        &json!({"path": "secret/key.txt"}),
    )
    .await;

    assert_eq!(
        worktree,
        "'secret/key.txt' is suppressed from this tool's results. If you need it, ask the user to \
         provide it."
    );
    assert_eq!(at_head, worktree);
}

#[tokio::test]
async fn a_revision_refuses_a_denied_file_as_the_working_tree_does() {
    if !has_git() {
        return;
    }

    let (_dir, root) = parity_repo();
    let policy = without_secret();

    let (worktree, at_head) = in_both(
        &root,
        Some(&policy),
        &[],
        "fs_read_file",
        &json!({"path": "secret/key.txt"}),
    )
    .await;

    assert_eq!(
        worktree,
        "Access denied: cannot read 'secret/key.txt'. Paths granting read: [.]. If required, ask \
         the user for explicit access."
    );
    assert_eq!(at_head, worktree);
}

#[tokio::test]
async fn a_revision_search_matches_what_a_clean_working_tree_search_matches() {
    if !has_git() {
        return;
    }

    let (_dir, root) = parity_repo();

    let (worktree, at_head) = in_both(
        &root,
        None,
        &[],
        "fs_grep_files",
        &json!({"pattern": "needle"}),
    )
    .await;
    assert_eq!(
        worktree,
        "docs-old/other.md (1 matches)\n1:needle\ndocs/guide.md (1 \
         matches)\n1:needle\ndocs/theme.css (1 matches)\n1:needle\nnotes (1 \
         matches)\n1:needle\nsecret/key.txt (1 matches)\n1:needle\nsrc/lib.rs (1 \
         matches)\n2:needle\nsrc/lib.rs.orig (1 matches)\n1:needle\n"
    );
    assert_eq!(at_head, worktree);

    let (worktree, at_head) = in_both(
        &root,
        None,
        &[],
        "fs_grep_files",
        &json!({"pattern": "needle", "context": 1, "paths": ["src/lib.rs"]}),
    )
    .await;
    assert_eq!(
        worktree,
        "src/lib.rs (1 matches)\n1-one\n2:needle\n3-three\n"
    );
    assert_eq!(at_head, worktree);
}

#[tokio::test]
async fn a_revision_search_reaches_a_named_ignored_directory_as_the_working_tree_does() {
    if !has_git() {
        return;
    }

    let (_dir, root) = parity_repo();

    let (worktree, at_head) = in_both(
        &root,
        None,
        &[],
        "fs_grep_files",
        &json!({"pattern": "needle", "paths": ["build"]}),
    )
    .await;

    assert_eq!(worktree, "build/out.txt (1 matches)\n1:needle\n");
    assert_eq!(at_head, worktree);
}

#[tokio::test]
async fn a_revision_documentation_search_matches_the_working_tree_one() {
    if !has_git() {
        return;
    }

    let (_dir, root) = parity_repo();

    let (worktree, at_head) = in_both(
        &root,
        None,
        &[],
        "fs_grep_user_docs",
        &json!({"pattern": "needle"}),
    )
    .await;

    // Markdown under `docs/` only: not `docs/theme.css`, not `docs-old/`.
    assert_eq!(worktree, "docs/guide.md (1 matches)\n1:needle\n");
    assert_eq!(at_head, worktree);
}

/// Create a repo with `a.txt` initialized to `base`, then fork `upstream`
/// (setting `a.txt` to `upstream`) and `feature` (setting `a.txt` to `feature`,
/// checked out).
fn diverged_repo(base: &str, upstream: &str, feature: &str) -> (Utf8TempDir, Utf8PathBuf) {
    let (dir, root) = init_repo();

    fs::write(root.join("a.txt"), base).unwrap();
    git(&root, &["add", "a.txt"]);
    git(&root, &["commit", "-m", "add a.txt"]);
    git(&root, &["branch", "upstream"]);

    git(&root, &["checkout", "-b", "feature"]);
    fs::write(root.join("a.txt"), feature).unwrap();
    git(&root, &["commit", "-am", "feature change"]);

    git(&root, &["checkout", "upstream"]);
    fs::write(root.join("a.txt"), upstream).unwrap();
    git(&root, &["commit", "-am", "upstream change"]);

    git(&root, &["checkout", "feature"]);

    (dir, root)
}

/// Create a diverged repo where `upstream` and `feature` modify the same line
/// of `a.txt`.
fn conflicting_repo() -> (Utf8TempDir, Utf8PathBuf) {
    diverged_repo("one\n", "upstream\n", "feature\n")
}

fn subjects(root: &Utf8Path) -> String {
    git(root, &["log", "--format=%s"])
}

fn rebase_in_progress(root: &Utf8Path) -> bool {
    let git_dir = git(root, &["rev-parse", "--absolute-git-dir"]);
    Utf8Path::new(git_dir.trim()).join("rebase-merge").exists()
}

#[tokio::test]
async fn rebase_replays_the_branch_onto_the_upstream() {
    if !has_git() {
        return;
    }

    let (_dir, root) = diverged_repo("1\n2\n3\n4\n5\n", "one\n2\n3\n4\n5\n", "1\n2\n3\n4\nfive\n");

    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    assert_eq!(
        subjects(&root),
        "feature change\nupstream change\nadd a.txt\ninit\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "one\n2\n3\n4\nfive\n"
    );
    assert!(!rebase_in_progress(&root));
}

#[tokio::test]
async fn a_conflicting_rebase_is_resolved_and_continued() {
    if !has_git() {
        return;
    }

    let (_dir, root) = conflicting_repo();

    let stopped = run_ok(
        ctx(&root),
        tool(
            "git_rebase",
            &json!({"action": "start", "upstream": "upstream"}),
        ),
    )
    .await;
    assert!(
        stopped.contains("<conflict>a.txt</conflict>"),
        "got: {stopped}"
    );
    assert!(rebase_in_progress(&root));

    // The ancestor section is there because the rebase asked for `diff3`.
    let conflicted = fs::read_to_string(root.join("a.txt")).unwrap();
    assert!(conflicted.contains("||||||| "), "got: {conflicted}");

    let refused = run_outcome(
        ctx(&root),
        tool("git_resolve", &json!({"paths": ["a.txt"]})),
    )
    .await;
    let Outcome::Error { message, .. } = refused else {
        panic!("expected the marked file to be refused, got {refused:?}");
    };
    assert_eq!(
        message,
        "Conflict markers remain in: a.txt. Remove them first, or set `take` to `ours` or \
         `theirs`."
    );

    fs::write(root.join("a.txt"), "upstream and feature\n").unwrap();
    let resolved = run_ok(
        ctx(&root),
        tool("git_resolve", &json!({"paths": ["a.txt"]})),
    )
    .await;
    assert_eq!(
        resolved,
        "Resolved: a.txt. Unresolved conflicts remaining: none."
    );

    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"action": "continue"})),
    )
    .await;

    assert!(!rebase_in_progress(&root));
    assert_eq!(
        subjects(&root),
        "feature change\nupstream change\nadd a.txt\ninit\n"
    );
    assert_eq!(
        git(&root, &["show", "HEAD:a.txt"]),
        "upstream and feature\n"
    );
}

/// Rebase a branch that deletes `a.txt` onto an upstream that modifies it, and
/// stop on the conflict.
async fn repo_stopped_on_a_deletion() -> (Utf8TempDir, Utf8PathBuf) {
    let (dir, root) = conflicting_repo();
    git(&root, &["rm", "--quiet", "a.txt"]);
    git(&root, &["commit", "--amend", "-m", "delete a.txt"]);

    let stopped = run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;
    assert!(
        stopped.contains("<conflict>a.txt</conflict>"),
        "got: {stopped}"
    );

    (dir, root)
}

/// Git keeps a path unmerged until it is resolved, even after its conflict
/// markers are removed.
#[tokio::test]
async fn listing_patches_names_a_conflicted_file_and_lists_the_others() {
    if !has_git() {
        return;
    }

    let (_dir, root) = conflicting_repo();
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;
    fs::write(root.join("a.txt"), "upstream and feature\n").unwrap();
    fs::write(root.join(".gitkeep"), "changed\n").unwrap();

    let content = run_ok(ctx(&root), tool("git_list_patches", &json!({}))).await;

    let id = &extract_patch_ids(&content)[0];
    assert_eq!(
        content,
        format!(
            "<patches>
    <warnings>
        <message>a.txt: the file is in conflict, so it cannot be staged by patch. Resolve the \
             conflict, then mark the file as resolved with `git_resolve`.</message>
    </warnings>
    <patch>
        <path>.gitkeep</path>
        <id>{id}</id>
        <diff>[0] +changed</diff>
    </patch>
</patches>"
        )
    );
}

/// A conflict in a generated file blocks the rebase like any other, so it is
/// reported by path instead of being folded into the `<generated>` summary.
#[tokio::test]
async fn listing_patches_names_a_conflicted_generated_file() {
    if !has_git() {
        return;
    }

    let (_dir, root) = conflicting_repo();
    fs::write(
        root.join(".git/info/attributes"),
        "*.txt linguist-generated\n",
    )
    .unwrap();
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    let content = run_ok(ctx(&root), tool("git_list_patches", &json!({}))).await;

    assert_eq!(
        content,
        "<patches>
    <warnings>
        <message>a.txt: the file is in conflict, so it cannot be staged by patch. Resolve the \
         conflict, then mark the file as resolved with `git_resolve`.</message>
    </warnings>
</patches>"
    );
}

/// Git prints an ordinary hunk for this conflict, which `git apply` rejects
/// because the path has no merged index entry.
#[tokio::test]
async fn listing_patches_offers_no_patch_for_a_file_deleted_on_one_side() {
    if !has_git() {
        return;
    }

    let (_dir, root) = repo_stopped_on_a_deletion().await;
    fs::write(root.join("a.txt"), "edited\n").unwrap();

    let content = run_ok(ctx(&root), tool("git_list_patches", &json!({}))).await;

    assert_eq!(
        content,
        "<patches>
    <warnings>
        <message>a.txt: the file is in conflict, so it cannot be staged by patch. Resolve the \
         conflict, then mark the file as resolved with `git_resolve`.</message>
    </warnings>
</patches>"
    );
}

#[tokio::test]
async fn staging_a_patch_of_a_conflicted_file_points_to_git_resolve() {
    if !has_git() {
        return;
    }

    let (_dir, root) = conflicting_repo();
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;
    fs::write(root.join("a.txt"), "upstream and feature\n").unwrap();

    let error = tools::run(
        ctx(&root),
        tool_with_answers(
            "git_stage_patch",
            &json!({"patches": [{"path": "a.txt", "ids": ["deadbeefcafe"]}]}),
            &json!({"stage_changes": true}),
        ),
    )
    .await
    .unwrap_err();

    assert_eq!(
        error.to_string(),
        "Failed to build patches:\na.txt: the file is in conflict, so it cannot be staged by \
         patch. Resolve the conflict, then mark the file as resolved with `git_resolve`."
    );
}

#[tokio::test]
async fn staging_lines_of_a_conflicted_file_points_to_git_resolve() {
    if !has_git() {
        return;
    }

    let (_dir, root) = conflicting_repo();
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;
    fs::write(root.join("a.txt"), "upstream and feature\n").unwrap();

    let error = tools::run(
        ctx(&root),
        tool(
            "git_stage_patch_lines",
            &json!({"path": "a.txt", "patch_id": "deadbeefcafe", "lines": [0]}),
        ),
    )
    .await
    .unwrap_err();

    assert_eq!(
        error.to_string(),
        "a.txt: the file is in conflict, so it cannot be staged by patch. Resolve the conflict, \
         then mark the file as resolved with `git_resolve`."
    );
}

/// During a rebase, `theirs` is the commit being replayed.
#[tokio::test]
async fn resolving_to_theirs_keeps_the_replayed_commit() {
    if !has_git() {
        return;
    }

    let (_dir, root) = conflicting_repo();
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    run_ok(
        ctx(&root),
        tool(
            "git_resolve",
            &json!({"paths": ["a.txt"], "take": "theirs"}),
        ),
    )
    .await;
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"action": "continue"})),
    )
    .await;

    assert_eq!(git(&root, &["show", "HEAD:a.txt"]), "feature\n");
    assert_eq!(git(&root, &["show", "HEAD~1:a.txt"]), "upstream\n");
}

#[tokio::test]
async fn resolving_refuses_a_path_that_is_not_in_conflict() {
    if !has_git() {
        return;
    }

    let (_dir, root) = conflicting_repo();
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;
    fs::write(root.join("stray.txt"), "stray\n").unwrap();

    let outcome = run_outcome(
        ctx(&root),
        tool(
            "git_resolve",
            &json!({"paths": ["stray.txt"], "take": "ours"}),
        ),
    )
    .await;

    let Outcome::Error { message, .. } = outcome else {
        panic!("expected the stray path to be refused, got {outcome:?}");
    };
    assert_eq!(
        message,
        "Not in conflict: stray.txt. Paths with unresolved conflicts: a.txt."
    );
    assert_eq!(
        git(&root, &[
            "diff",
            "--cached",
            "--name-only",
            "--",
            "stray.txt"
        ]),
        ""
    );
}

#[tokio::test]
async fn aborting_puts_the_branch_back() {
    if !has_git() {
        return;
    }

    let (_dir, root) = conflicting_repo();
    let before = git(&root, &["rev-parse", "HEAD"]);
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    run_ok(ctx(&root), tool("git_rebase", &json!({"action": "abort"}))).await;

    assert!(!rebase_in_progress(&root));
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), before);
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "feature\n");
}

/// Uncommitted changes are carried across the rebase as a WIP commit rather
/// than pushed onto the shared stash stack.
#[tokio::test]
async fn rebase_puts_uncommitted_changes_back_after_replaying() {
    if !has_git() {
        return;
    }

    let (_dir, root) = diverged_repo("1\n2\n3\n4\n5\n", "one\n2\n3\n4\n5\n", "1\n2\n3\n4\nfive\n");
    fs::write(root.join(".gitkeep"), "wip\n").unwrap();

    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    assert!(!rebase_in_progress(&root));
    assert_eq!(
        subjects(&root),
        "feature change\nupstream change\nadd a.txt\ninit\n"
    );
    assert_eq!(fs::read_to_string(root.join(".gitkeep")).unwrap(), "wip\n");
    assert_eq!(git(&root, &["stash", "list"]), "");
}

/// Conflicts are resolved on a tree without the uncommitted changes, so
/// `git_resolve` cannot stage them into the replayed commit.
#[tokio::test]
async fn a_stopped_rebase_holds_uncommitted_changes_off_the_stash_stack() {
    if !has_git() {
        return;
    }

    let (_dir, root) = conflicting_repo();
    fs::write(root.join(".gitkeep"), "wip\n").unwrap();

    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    assert!(rebase_in_progress(&root));
    assert_eq!(fs::read_to_string(root.join(".gitkeep")).unwrap(), "");
    assert_eq!(git(&root, &["stash", "list"]), "");

    run_ok(
        ctx(&root),
        tool(
            "git_resolve",
            &json!({"paths": ["a.txt"], "take": "theirs"}),
        ),
    )
    .await;
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"action": "continue"})),
    )
    .await;

    assert!(!rebase_in_progress(&root));
    assert_eq!(git(&root, &["show", "HEAD:.gitkeep"]), "");
    assert_eq!(fs::read_to_string(root.join(".gitkeep")).unwrap(), "wip\n");
    assert_eq!(git(&root, &["stash", "list"]), "");
}

#[tokio::test]
async fn aborting_puts_uncommitted_changes_back() {
    if !has_git() {
        return;
    }

    let (_dir, root) = conflicting_repo();
    fs::write(root.join(".gitkeep"), "wip\n").unwrap();
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    assert!(rebase_in_progress(&root));
    assert_eq!(fs::read_to_string(root.join(".gitkeep")).unwrap(), "");

    run_ok(ctx(&root), tool("git_rebase", &json!({"action": "abort"}))).await;

    assert!(!rebase_in_progress(&root));
    assert_eq!(fs::read_to_string(root.join(".gitkeep")).unwrap(), "wip\n");
    assert_eq!(git(&root, &["stash", "list"]), "");
}

#[tokio::test]
async fn staged_changes_come_back_staged() {
    if !has_git() {
        return;
    }

    let (_dir, root) = diverged_repo("1\n2\n3\n4\n5\n", "one\n2\n3\n4\n5\n", "1\n2\n3\n4\nfive\n");
    fs::write(root.join(".gitkeep"), "staged\n").unwrap();
    git(&root, &["add", ".gitkeep"]);

    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    assert_eq!(
        fs::read_to_string(root.join(".gitkeep")).unwrap(),
        "staged\n"
    );
    assert_eq!(
        git(&root, &["diff", "--cached", "--name-only"]),
        ".gitkeep\n"
    );
    assert_eq!(git(&root, &["diff", "--name-only"]), "");
}

/// Staged content exists only in the index after reverting the working tree to
/// the committed content.
#[tokio::test]
async fn a_staged_edit_reverted_in_the_working_tree_survives() {
    if !has_git() {
        return;
    }

    let (_dir, root) = diverged_repo("1\n2\n3\n4\n5\n", "one\n2\n3\n4\n5\n", "1\n2\n3\n4\nfive\n");
    fs::write(root.join(".gitkeep"), "staged\n").unwrap();
    git(&root, &["add", ".gitkeep"]);
    fs::write(root.join(".gitkeep"), "").unwrap();

    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    assert!(!rebase_in_progress(&root));
    assert_eq!(
        subjects(&root),
        "feature change\nupstream change\nadd a.txt\ninit\n"
    );
    assert_eq!(git(&root, &["show", ":.gitkeep"]), "staged\n");
    assert_eq!(fs::read_to_string(root.join(".gitkeep")).unwrap(), "");
}

/// Branch `c` was created from `b`, whose commits were then squash-merged onto
/// the default branch.
/// Using `onto` replays only `c`'s commit without conflicting on `b`'s commits.
#[tokio::test]
async fn rebase_onto_replays_only_the_commits_after_upstream() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    let main = git(&root, &["rev-parse", "--abbrev-ref", "HEAD"]);
    let main = main.trim();

    git(&root, &["checkout", "-b", "b"]);
    fs::write(root.join("b.txt"), "b1\n").unwrap();
    git(&root, &["add", "b.txt"]);
    git(&root, &["commit", "-m", "b1"]);
    fs::write(root.join("b.txt"), "b2\n").unwrap();
    git(&root, &["commit", "-am", "b2"]);

    git(&root, &["checkout", "-b", "c"]);
    fs::write(root.join("c.txt"), "c\n").unwrap();
    git(&root, &["add", "c.txt"]);
    git(&root, &["commit", "-m", "c"]);

    git(&root, &["checkout", main]);
    fs::write(root.join("b.txt"), "b2\n").unwrap();
    git(&root, &["add", "b.txt"]);
    git(&root, &["commit", "-m", "squashed b"]);
    git(&root, &["checkout", "c"]);

    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "b", "onto": main})),
    )
    .await;

    assert!(!rebase_in_progress(&root));
    assert_eq!(subjects(&root), "c\nsquashed b\ninit\n");
}

/// Clone `remote`, then add a `feature change` commit to the clone and an
/// `upstream change` commit to the remote, so the clone's remote-tracking
/// branch is one commit behind.
/// Returns the clone and the branch name.
fn behind_clone(remote: &Utf8Path) -> (Utf8TempDir, Utf8PathBuf, String) {
    let dir = camino_tempfile::tempdir().unwrap();
    git(dir.path(), &["clone", remote.as_str(), "clone"]);
    let root = dir.path().join("clone");
    git(&root, &["config", "user.email", "test@test.com"]);
    git(&root, &["config", "user.name", "Test"]);

    fs::write(root.join("feature.txt"), "feature\n").unwrap();
    git(&root, &["add", "feature.txt"]);
    git(&root, &["commit", "-m", "feature change"]);

    fs::write(remote.join("upstream.txt"), "upstream\n").unwrap();
    git(remote, &["add", "upstream.txt"]);
    git(remote, &["commit", "-m", "upstream change"]);

    let branch = git(remote, &["rev-parse", "--abbrev-ref", "HEAD"]);
    (dir, root, branch.trim().to_owned())
}

/// Without the fetch, `origin/<branch>` is still the commit the clone was made
/// from, and the rebase would have nothing to replay onto.
#[tokio::test]
async fn rebase_fetches_the_upstreams_remote_first() {
    if !has_git() {
        return;
    }

    let (_remote_dir, remote) = init_repo();
    let (_dir, root, branch) = behind_clone(&remote);

    let content = run_ok(
        ctx(&root),
        tool(
            "git_rebase",
            &json!({"upstream": format!("origin/{branch}")}),
        ),
    )
    .await;

    assert!(
        content.contains("<remote>origin</remote>"),
        "got: {content}"
    );
    assert_eq!(subjects(&root), "feature change\nupstream change\ninit\n");
}

#[tokio::test]
async fn rebase_without_fetching_uses_the_remote_tracking_branch_as_it_is() {
    if !has_git() {
        return;
    }

    let (_remote_dir, remote) = init_repo();
    let (_dir, root, branch) = behind_clone(&remote);
    let mut rebase = tool(
        "git_rebase",
        &json!({"upstream": format!("origin/{branch}")}),
    );
    rebase.options.insert("fetch".to_owned(), json!(false));

    run_ok(ctx(&root), rebase).await;

    assert_eq!(subjects(&root), "feature change\ninit\n");
}

/// `[ab].txt` read as a pattern also matches `a.txt`.
const PATTERN_NAMED: &str = "[ab].txt";

#[tokio::test]
async fn unstaging_a_pattern_named_file_leaves_the_files_it_would_match() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("a.txt"), "a\n").unwrap();
    fs::write(root.join(PATTERN_NAMED), "pattern\n").unwrap();
    git(&root, &["add", "--", "a.txt", PATTERN_NAMED]);

    run_ok(
        ctx(&root),
        tool("git_unstage", &json!({"paths": [PATTERN_NAMED]})),
    )
    .await;

    assert_eq!(git(&root, &["diff", "--cached", "--name-only"]), "a.txt\n");
}

#[tokio::test]
async fn adding_intent_for_a_pattern_named_file_leaves_the_files_it_would_match() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("a.txt"), "a\n").unwrap();
    fs::write(root.join(PATTERN_NAMED), "pattern\n").unwrap();

    run_ok(
        ctx(&root),
        tool("git_add_intent", &json!({"paths": [PATTERN_NAMED]})),
    )
    .await;

    assert_eq!(
        git(&root, &["ls-files", "--others", "--exclude-standard"]),
        "a.txt\n"
    );
}

#[tokio::test]
async fn resolving_a_pattern_named_file_leaves_the_conflicts_it_would_match() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    for path in ["a.txt", PATTERN_NAMED] {
        fs::write(root.join(path), "base\n").unwrap();
    }
    git(&root, &["add", "--", "a.txt", PATTERN_NAMED]);
    git(&root, &["commit", "-m", "base"]);
    git(&root, &["branch", "upstream"]);
    git(&root, &["checkout", "-b", "feature"]);
    for path in ["a.txt", PATTERN_NAMED] {
        fs::write(root.join(path), "feature\n").unwrap();
    }
    git(&root, &["commit", "-am", "feature"]);
    git(&root, &["checkout", "upstream"]);
    for path in ["a.txt", PATTERN_NAMED] {
        fs::write(root.join(path), "upstream\n").unwrap();
    }
    git(&root, &["commit", "-am", "upstream"]);
    git(&root, &["checkout", "feature"]);
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    let resolved = run_ok(
        ctx(&root),
        tool(
            "git_resolve",
            &json!({"paths": [PATTERN_NAMED], "take": "theirs"}),
        ),
    )
    .await;

    assert_eq!(
        resolved,
        "Resolved: [ab].txt. Unresolved conflicts remaining: a.txt."
    );
    assert_eq!(
        git(&root, &["diff", "--name-only", "--diff-filter=U"]),
        "a.txt\n"
    );
}

/// Return refs under `refs/worktree/`, which `git_rebase` must not leave
/// behind.
fn worktree_refs(root: &Utf8Path) -> String {
    git(root, &[
        "for-each-ref",
        "--format=%(refname)",
        "refs/worktree/",
    ])
}

/// Create a [`diverged_repo`] with non-conflicting branch commits plus an
/// uncommitted edit to the line modified by `upstream`.
fn dirty_conflicting_repo() -> (Utf8TempDir, Utf8PathBuf) {
    let (dir, root) = diverged_repo("1\n2\n3\n4\n5\n", "one\n2\n3\n4\n5\n", "1\n2\n3\n4\nfive\n");
    fs::write(root.join("a.txt"), "uno\n2\n3\n4\nfive\n").unwrap();
    (dir, root)
}

/// Conflicts while reapplying uncommitted changes are resolved and continued
/// like any other rebase conflict, leaving the changes unstaged.
#[tokio::test]
async fn conflicts_from_putting_changes_back_are_resolved_and_continued() {
    if !has_git() {
        return;
    }

    let (_dir, root) = dirty_conflicting_repo();

    let stopped = run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;
    assert!(
        stopped.contains("<conflict>a.txt</conflict>"),
        "got: {stopped}"
    );
    assert!(
        stopped.contains("reapplying the uncommitted changes conflicted"),
        "got: {stopped}"
    );
    // Reapplying the changes is replaying the final WIP commit.
    assert!(rebase_in_progress(&root));
    assert_eq!(
        subjects(&root),
        "feature change\nupstream change\nadd a.txt\ninit\n"
    );
    assert_eq!(git(&root, &["stash", "list"]), "");

    let restarted = run_outcome(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;
    let Outcome::Error { message, .. } = restarted else {
        panic!("expected a second rebase to be refused, got {restarted:?}");
    };
    assert_eq!(
        message,
        "A rebase is already in progress. Continue, skip, or abort it first."
    );

    fs::write(root.join("a.txt"), "uno\n2\n3\n4\nfive\n").unwrap();
    run_ok(
        ctx(&root),
        tool("git_resolve", &json!({"paths": ["a.txt"]})),
    )
    .await;
    let done = run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"action": "continue"})),
    )
    .await;

    assert!(
        done.contains("Uncommitted changes have been restored"),
        "got: {done}"
    );
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "uno\n2\n3\n4\nfive\n"
    );
    assert_eq!(git(&root, &["diff", "--cached", "--name-only"]), "");
    assert_eq!(git(&root, &["diff", "--name-only"]), "a.txt\n");
    assert_eq!(worktree_refs(&root), "");
    assert_eq!(git(&root, &["stash", "list"]), "");
}

/// Aborting while reapplying uncommitted changes rolls back the entire rebase
/// and restores the changes to the index and working tree.
#[tokio::test]
async fn aborting_while_putting_changes_back_undoes_the_whole_rebase() {
    if !has_git() {
        return;
    }

    let (_dir, root) = dirty_conflicting_repo();
    fs::write(root.join(".gitkeep"), "staged\n").unwrap();
    git(&root, &["add", ".gitkeep"]);
    let before = git(&root, &["rev-parse", "HEAD"]);
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    run_ok(ctx(&root), tool("git_rebase", &json!({"action": "abort"}))).await;

    assert_eq!(git(&root, &["rev-parse", "HEAD"]), before);
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "uno\n2\n3\n4\nfive\n"
    );
    assert_eq!(
        git(&root, &["diff", "--cached", "--name-only"]),
        ".gitkeep\n"
    );
    assert_eq!(git(&root, &["diff", "--name-only"]), "a.txt\n");
    assert_eq!(worktree_refs(&root), "");
}

#[tokio::test]
async fn an_unknown_upstream_is_refused_before_anything_moves() {
    if !has_git() {
        return;
    }

    let (_dir, root) = dirty_conflicting_repo();
    fs::write(root.join(".gitkeep"), "staged\n").unwrap();
    git(&root, &["add", ".gitkeep"]);
    let before = git(&root, &["rev-parse", "HEAD"]);

    let outcome = run_outcome(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "no-such-branch"})),
    )
    .await;

    let Outcome::Error { message, .. } = outcome else {
        panic!("expected the unknown upstream to be refused, got {outcome:?}");
    };
    assert_eq!(message, "`no-such-branch` is not a commit.");
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), before);
    assert_eq!(
        git(&root, &["diff", "--cached", "--name-only"]),
        ".gitkeep\n"
    );
    assert_eq!(git(&root, &["diff", "--name-only"]), "a.txt\n");
}

/// When a `pre-rebase` hook rejects the rebase after the WIP commit is created,
/// `git_rebase` resets the WIP commit.
#[cfg(unix)]
#[tokio::test]
async fn a_rebase_that_does_not_start_takes_the_changes_back_out() {
    use std::os::unix::fs::PermissionsExt as _;

    if !has_git() {
        return;
    }

    let (_dir, root) = dirty_conflicting_repo();
    let before = git(&root, &["rev-parse", "HEAD"]);
    let hook = root.join(".git/hooks/pre-rebase");
    fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

    let content = run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    assert!(
        content.contains("The rebase did not start"),
        "got: {content}"
    );
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), before);
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "uno\n2\n3\n4\nfive\n"
    );
    assert_eq!(git(&root, &["diff", "--name-only"]), "a.txt\n");
}

/// When a stopped rebase is continued manually, the WIP commit remains at
/// `HEAD` until the next `continue` resets it.
#[tokio::test]
async fn a_rebase_finished_by_hand_is_settled_by_continue() {
    if !has_git() {
        return;
    }

    let (_dir, root) = conflicting_repo();
    fs::write(root.join(".gitkeep"), "wip\n").unwrap();
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    fs::write(root.join("a.txt"), "by hand\n").unwrap();
    git(&root, &["add", "a.txt"]);
    Command::new("git")
        .args(["rebase", "--continue"])
        .current_dir(&root)
        .env("GIT_CONFIG_GLOBAL", "")
        .env("GIT_CONFIG_SYSTEM", "")
        .env("GIT_EDITOR", "true")
        .output()
        .unwrap();
    assert!(!rebase_in_progress(&root));
    assert!(
        subjects(&root).starts_with("WIP: uncommitted changes set aside by git_rebase\n"),
        "got: {}",
        subjects(&root)
    );

    let done = run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"action": "continue"})),
    )
    .await;

    assert!(
        done.contains("Uncommitted changes have been restored"),
        "got: {done}"
    );
    assert_eq!(
        subjects(&root),
        "feature change\nupstream change\nadd a.txt\ninit\n"
    );
    assert_eq!(fs::read_to_string(root.join(".gitkeep")).unwrap(), "wip\n");
}

#[tokio::test]
async fn skipping_the_uncommitted_changes_is_refused() {
    if !has_git() {
        return;
    }

    let (_dir, root) = dirty_conflicting_repo();
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    let outcome = run_outcome(ctx(&root), tool("git_rebase", &json!({"action": "skip"}))).await;

    let Outcome::Error { message, .. } = outcome else {
        panic!("expected skipping the WIP commit to be refused, got {outcome:?}");
    };
    assert_eq!(
        message,
        "The rebase stopped while reapplying uncommitted changes; skipping would discard them. \
         Resolve the conflicts and continue, or abort."
    );
    assert!(rebase_in_progress(&root));
}

/// The assistant marks new files intent-to-add before staging them, so a branch
/// mid-commit often has some.
#[tokio::test]
async fn intent_to_add_files_survive_a_rebase() {
    if !has_git() {
        return;
    }

    let (_dir, root) = diverged_repo("1\n2\n3\n4\n5\n", "one\n2\n3\n4\n5\n", "1\n2\n3\n4\nfive\n");
    fs::write(root.join("new.txt"), "new\n").unwrap();
    git(&root, &["add", "--intent-to-add", "new.txt"]);

    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    assert_eq!(
        subjects(&root),
        "feature change\nupstream change\nadd a.txt\ninit\n"
    );
    assert_eq!(fs::read_to_string(root.join("new.txt")).unwrap(), "new\n");
    assert_eq!(
        git(&root, &["diff", "--name-only", "--diff-filter=A"]),
        "new.txt\n"
    );
    assert_eq!(worktree_refs(&root), "");
}

#[tokio::test]
async fn intent_to_add_files_are_marked_again_after_an_abort() {
    if !has_git() {
        return;
    }

    let (_dir, root) = conflicting_repo();
    fs::write(root.join("new.txt"), "new\n").unwrap();
    git(&root, &["add", "--intent-to-add", "new.txt"]);
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;
    assert!(rebase_in_progress(&root));

    run_ok(ctx(&root), tool("git_rebase", &json!({"action": "abort"}))).await;

    assert_eq!(
        git(&root, &["diff", "--name-only", "--diff-filter=A"]),
        "new.txt\n"
    );
}

/// `diverged_repo`, plus a local `new.txt` that the upstream also adds, with
/// different content.
///
/// `mark` is the git command to run on it, or empty to leave it untracked.
fn upstream_adds_local_file(mark: &[&str]) -> (Utf8TempDir, Utf8PathBuf) {
    let (dir, root) = diverged_repo("1\n2\n3\n4\n5\n", "one\n2\n3\n4\n5\n", "1\n2\n3\n4\nfive\n");
    git(&root, &["checkout", "upstream"]);
    fs::write(root.join("new.txt"), "upstream\n").unwrap();
    git(&root, &["add", "new.txt"]);
    git(&root, &["commit", "-m", "upstream adds new.txt"]);
    git(&root, &["checkout", "feature"]);

    fs::write(root.join("new.txt"), "local\n").unwrap();
    if !mark.is_empty() {
        git(&root, mark);
    }
    (dir, root)
}

/// Checking out `upstream` would fail to overwrite the local `new.txt`, so it
/// is included in the WIP commit and surfaces as an add/add conflict when
/// reapplied.
#[tokio::test]
async fn an_intent_to_add_file_the_upstream_also_adds_conflicts_when_put_back() {
    if !has_git() {
        return;
    }

    let (_dir, root) = upstream_adds_local_file(&["add", "--intent-to-add", "new.txt"]);

    let stopped = run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;
    assert!(
        stopped.contains("<conflict>new.txt</conflict>"),
        "got: {stopped}"
    );
    assert_eq!(
        subjects(&root),
        "feature change\nupstream adds new.txt\nupstream change\nadd a.txt\ninit\n"
    );

    fs::write(root.join("new.txt"), "upstream and local\n").unwrap();
    run_ok(
        ctx(&root),
        tool("git_resolve", &json!({"paths": ["new.txt"]})),
    )
    .await;
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"action": "continue"})),
    )
    .await;

    assert_eq!(
        fs::read_to_string(root.join("new.txt")).unwrap(),
        "upstream and local\n"
    );
    assert_eq!(git(&root, &["diff", "--name-only"]), "new.txt\n");
    assert_eq!(git(&root, &["diff", "--cached", "--name-only"]), "");
    assert_eq!(worktree_refs(&root), "");
}

#[tokio::test]
async fn an_untracked_file_the_upstream_also_adds_conflicts_when_put_back() {
    if !has_git() {
        return;
    }

    let (_dir, root) = upstream_adds_local_file(&[]);

    let stopped = run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;
    assert!(
        stopped.contains("<conflict>new.txt</conflict>"),
        "got: {stopped}"
    );

    run_ok(
        ctx(&root),
        tool(
            "git_resolve",
            &json!({"paths": ["new.txt"], "take": "theirs"}),
        ),
    )
    .await;
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"action": "continue"})),
    )
    .await;

    assert_eq!(fs::read_to_string(root.join("new.txt")).unwrap(), "local\n");
    assert_eq!(git(&root, &["diff", "--name-only"]), "new.txt\n");
    assert_eq!(worktree_refs(&root), "");
}

/// The upstream does not add it, so it never leaves the working tree.
#[tokio::test]
async fn an_untracked_file_the_upstream_does_not_add_stays_untracked() {
    if !has_git() {
        return;
    }

    let (_dir, root) = diverged_repo("1\n2\n3\n4\n5\n", "one\n2\n3\n4\n5\n", "1\n2\n3\n4\nfive\n");
    fs::write(root.join("scratch.txt"), "scratch\n").unwrap();
    fs::write(root.join(".gitkeep"), "wip\n").unwrap();

    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    assert_eq!(
        git(&root, &["ls-files", "--others", "--exclude-standard"]),
        "scratch.txt\n"
    );
    assert_eq!(fs::read_to_string(root.join(".gitkeep")).unwrap(), "wip\n");
}

/// Both come back intent-to-add, including the file that was untracked.
#[tokio::test]
async fn aborting_brings_set_aside_new_files_back_intent_to_add() {
    if !has_git() {
        return;
    }

    let (_dir, root) = upstream_adds_local_file(&[]);
    fs::write(root.join("ita.txt"), "ita\n").unwrap();
    git(&root, &["add", "--intent-to-add", "ita.txt"]);
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    run_ok(ctx(&root), tool("git_rebase", &json!({"action": "abort"}))).await;

    assert_eq!(fs::read_to_string(root.join("new.txt")).unwrap(), "local\n");
    assert_eq!(
        git(&root, &["ls-files", "--others", "--exclude-standard"]),
        ""
    );
    assert_eq!(
        git(&root, &["diff", "--name-only", "--diff-filter=A"]),
        "ita.txt\nnew.txt\n"
    );
    assert_eq!(git(&root, &["diff", "--cached", "--name-only"]), "");
    assert_eq!(worktree_refs(&root), "");
}

#[tokio::test]
async fn a_failed_fetch_leaves_the_working_tree_alone() {
    if !has_git() {
        return;
    }

    let (_dir, root) = dirty_conflicting_repo();
    git(&root, &[
        "remote",
        "add",
        "origin",
        "/nonexistent/repository",
    ]);

    let outcome = run_outcome(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "origin/main"})),
    )
    .await;

    let Outcome::Error { message, .. } = outcome else {
        panic!("expected the failed fetch to stop the rebase, got {outcome:?}");
    };
    assert!(
        message.starts_with("Fetching `origin` failed, so the rebase did not start:"),
        "got: {message}"
    );
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "uno\n2\n3\n4\nfive\n"
    );
    assert_eq!(worktree_refs(&root), "");
}

/// Three commits on `feature` after `upstream`, each adding its own file.
fn three_commit_branch() -> (Utf8TempDir, Utf8PathBuf) {
    let (dir, root) = init_repo();
    git(&root, &["branch", "upstream"]);
    git(&root, &["checkout", "-b", "feature"]);
    for name in ["one", "two", "three"] {
        fs::write(root.join(format!("{name}.txt")), format!("{name}\n")).unwrap();
        git(&root, &["add", &format!("{name}.txt")]);
        git(&root, &["commit", "-m", name]);
    }
    (dir, root)
}

#[tokio::test]
async fn a_todo_rewords_drops_and_squashes_commits() {
    if !has_git() {
        return;
    }

    let (_dir, root) = three_commit_branch();

    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({
            "upstream": "upstream",
            "todo": [
                {"commit": "HEAD~2", "action": "reword", "message": "first, reworded\n\nWith a body."},
                {"commit": "HEAD~1", "action": "drop"},
                {"commit": "HEAD", "action": "squash", "message": "one and three"},
            ],
        })),
    )
    .await;

    assert!(!rebase_in_progress(&root));
    assert_eq!(subjects(&root), "one and three\ninit\n");
    assert_eq!(
        git(&root, &["show", "--name-only", "--format=", "HEAD"]),
        "one.txt\nthree.txt\n"
    );
    assert!(!root.join("two.txt").exists());
}

#[tokio::test]
async fn a_todo_reorders_commits() {
    if !has_git() {
        return;
    }

    let (_dir, root) = three_commit_branch();

    run_ok(
        ctx(&root),
        tool(
            "git_rebase",
            &json!({
                "upstream": "upstream",
                "todo": [
                    {"commit": "HEAD", "action": "pick"},
                    {"commit": "HEAD~2", "action": "reword", "message": "one, reworded"},
                    {"commit": "HEAD~1", "action": "pick"},
                ],
            }),
        ),
    )
    .await;

    assert_eq!(subjects(&root), "two\none, reworded\nthree\ninit\n");
}

/// Rewording picks a `commit-tree` copy carrying the new message, so continuing
/// after a conflict commits with that message.
#[tokio::test]
async fn a_todo_carries_on_after_a_conflict() {
    if !has_git() {
        return;
    }

    let (_dir, root) = conflicting_repo();
    run_ok(
        ctx(&root),
        tool(
            "git_rebase",
            &json!({
                "upstream": "upstream",
                "todo": [{"commit": "feature", "action": "reword", "message": "feature, reworded"}],
            }),
        ),
    )
    .await;
    assert!(rebase_in_progress(&root));

    run_ok(
        ctx(&root),
        tool(
            "git_resolve",
            &json!({"paths": ["a.txt"], "take": "theirs"}),
        ),
    )
    .await;
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"action": "continue"})),
    )
    .await;

    assert!(!rebase_in_progress(&root));
    assert_eq!(
        subjects(&root),
        "feature, reworded\nupstream change\nadd a.txt\ninit\n"
    );
}

/// `upstream` includes `dup`'s change inside a larger commit, so `dup` is not
/// skipped as a cherry-pick but becomes empty when replayed and is dropped.
/// Its reword must not affect the preceding `keep` commit.
#[tokio::test]
async fn rewording_a_commit_that_becomes_empty_leaves_the_one_before_alone() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("a.txt"), "1\n").unwrap();
    git(&root, &["add", "a.txt"]);
    git(&root, &["commit", "-m", "add a.txt"]);
    git(&root, &["branch", "upstream"]);

    git(&root, &["checkout", "-b", "feature"]);
    fs::write(root.join("keep.txt"), "keep\n").unwrap();
    git(&root, &["add", "keep.txt"]);
    git(&root, &["commit", "-m", "keep"]);
    fs::write(root.join("a.txt"), "one\n").unwrap();
    git(&root, &["commit", "-am", "dup"]);

    git(&root, &["checkout", "upstream"]);
    fs::write(root.join("a.txt"), "one\n").unwrap();
    fs::write(root.join("b.txt"), "b\n").unwrap();
    git(&root, &["add", "a.txt", "b.txt"]);
    git(&root, &["commit", "-m", "upstream change"]);
    git(&root, &["checkout", "feature"]);

    run_ok(
        ctx(&root),
        tool(
            "git_rebase",
            &json!({
                "upstream": "upstream",
                "todo": [
                    {"commit": "HEAD~1", "action": "pick"},
                    {"commit": "HEAD", "action": "reword", "message": "dup, reworded"},
                ],
            }),
        ),
    )
    .await;

    assert!(!rebase_in_progress(&root));
    assert_eq!(subjects(&root), "keep\nupstream change\nadd a.txt\ninit\n");
}

/// The rebase stopped with a reworded commit and uncommitted changes still to
/// replay, all of it held in git's own rebase state.
#[tokio::test]
async fn a_stopped_rebase_keeps_no_state_of_its_own() {
    if !has_git() {
        return;
    }

    let (_dir, root) = conflicting_repo();
    fs::write(root.join(".gitkeep"), "wip\n").unwrap();
    run_ok(
        ctx(&root),
        tool(
            "git_rebase",
            &json!({
                "upstream": "upstream",
                "todo": [{"commit": "feature", "action": "reword", "message": "reworded"}],
            }),
        ),
    )
    .await;
    assert!(rebase_in_progress(&root));

    let git_dir = git(&root, &["rev-parse", "--absolute-git-dir"]);
    let mut entries: Vec<String> = fs::read_dir(git_dir.trim())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.contains("jp"))
        .collect();
    entries.sort();
    assert_eq!(entries, Vec::<String>::new());
    assert_eq!(worktree_refs(&root), "");
}

/// The todo picks a copy of the reworded commit in place of the original, which
/// this setting would otherwise report as a dropped commit.
#[tokio::test]
async fn a_reword_survives_a_strict_missing_commits_check() {
    if !has_git() {
        return;
    }

    let (_dir, root) = three_commit_branch();
    git(&root, &["config", "rebase.missingCommitsCheck", "error"]);

    run_ok(
        ctx(&root),
        tool(
            "git_rebase",
            &json!({
                "upstream": "upstream",
                "todo": [
                    {"commit": "HEAD~2", "action": "reword", "message": "one, reworded"},
                    {"commit": "HEAD~1", "action": "pick"},
                    {"commit": "HEAD", "action": "pick"},
                ],
            }),
        ),
    )
    .await;

    assert_eq!(subjects(&root), "three\ntwo\none, reworded\ninit\n");
}

/// A message reaches git on standard input, so text that a shell would expand
/// lands in the commit as written.
#[tokio::test]
async fn a_reword_message_is_never_run_by_a_shell() {
    if !has_git() {
        return;
    }

    let (_dir, root) = three_commit_branch();
    let message = "$(touch pwned) `touch pwned` 'quoted' \"double\"\n\nexec touch pwned";

    run_ok(
        ctx(&root),
        tool(
            "git_rebase",
            &json!({
                "upstream": "upstream",
                "todo": [
                    {"commit": "HEAD~2", "action": "pick"},
                    {"commit": "HEAD~1", "action": "pick"},
                    {"commit": "HEAD", "action": "reword", "message": message},
                ],
            }),
        ),
    )
    .await;

    assert_eq!(
        git(&root, &["log", "-1", "--format=%B"]),
        format!("{message}\n")
    );
    assert!(!root.join("pwned").exists());
}

#[tokio::test]
async fn a_todo_that_leaves_out_a_commit_is_refused_before_anything_moves() {
    if !has_git() {
        return;
    }

    let (_dir, root) = three_commit_branch();
    let before = git(&root, &["rev-parse", "HEAD"]);

    let outcome = run_outcome(
        ctx(&root),
        tool(
            "git_rebase",
            &json!({
                "upstream": "upstream",
                "todo": [{"commit": "HEAD", "action": "pick"}],
            }),
        ),
    )
    .await;

    let Outcome::Error { message, .. } = outcome else {
        panic!("expected the partial todo to be refused, got {outcome:?}");
    };
    assert!(message.starts_with("The todo omits "), "got: {message}");
    assert!(message.contains("(one)"), "got: {message}");
    assert!(message.contains("(two)"), "got: {message}");
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), before);
}

/// Run git where it may fail, returning whether it succeeded.
fn git_may_fail(root: &Utf8Path, args: &[&str]) -> bool {
    Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "")
        .env("GIT_CONFIG_SYSTEM", "")
        .output()
        .unwrap()
        .status
        .success()
}

async fn rebase_refusal(root: &Utf8Path, arguments: &Value) -> String {
    let outcome = run_outcome(ctx(root), tool("git_rebase", arguments)).await;
    let Outcome::Error { message, .. } = outcome else {
        panic!("expected the rebase to be refused, got {outcome:?}");
    };
    message
}

/// All conflicts are resolved, but the merge is not committed yet.
/// Committing the index into a WIP commit would drop the merge's second parent.
#[tokio::test]
async fn a_merge_in_progress_is_refused_before_anything_moves() {
    if !has_git() {
        return;
    }

    let (_dir, root) = conflicting_repo();
    git(&root, &["branch", "target", "upstream"]);
    assert!(!git_may_fail(&root, &["merge", "upstream"]));
    fs::write(root.join("a.txt"), "merged\n").unwrap();
    git(&root, &["add", "a.txt"]);
    let before = git(&root, &["rev-parse", "HEAD"]);

    let message = rebase_refusal(&root, &json!({"upstream": "target"})).await;

    assert_eq!(
        message,
        "A merge is in progress. Commit or abort it before starting a rebase."
    );
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), before);
    assert!(git_may_fail(&root, &[
        "rev-parse",
        "--verify",
        "--quiet",
        "MERGE_HEAD"
    ]));
    assert_eq!(git(&root, &["show", ":a.txt"]), "merged\n");
}

/// A conflicting `git stash apply` leaves unmerged paths without an operation
/// in progress.
/// Creating a WIP commit would commit the conflict markers.
#[tokio::test]
async fn unresolved_conflicts_are_refused_before_anything_moves() {
    if !has_git() {
        return;
    }

    let (_dir, root) = conflicting_repo();
    fs::write(root.join("a.txt"), "stashed\n").unwrap();
    git(&root, &["stash", "push", "--quiet"]);
    fs::write(root.join("a.txt"), "committed\n").unwrap();
    git(&root, &["commit", "-qam", "diverge"]);
    assert!(!git_may_fail(&root, &["stash", "apply", "--quiet"]));
    let before = git(&root, &["rev-parse", "HEAD"]);

    let message = rebase_refusal(&root, &json!({"upstream": "upstream"})).await;

    assert_eq!(
        message,
        "Unresolved conflicts remain in: a.txt. Resolve them before starting a rebase."
    );
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), before);
    assert_eq!(
        git(&root, &["diff", "--name-only", "--diff-filter=U"]),
        "a.txt\n"
    );
}

/// In-place rewrite on a dirty tree: `HEAD`-relative revisions resolve before
/// WIP commits advance `HEAD`.
#[tokio::test]
async fn a_head_relative_todo_on_a_dirty_tree_rewrites_the_commits_it_named() {
    if !has_git() {
        return;
    }

    let (_dir, root) = three_commit_branch();
    fs::write(root.join(".gitkeep"), "wip\n").unwrap();

    run_ok(
        ctx(&root),
        tool(
            "git_rebase",
            &json!({
                "upstream": "HEAD~2",
                "todo": [
                    {"commit": "HEAD~1", "action": "drop"},
                    {"commit": "HEAD", "action": "pick"},
                ],
            }),
        ),
    )
    .await;

    assert!(!rebase_in_progress(&root));
    assert_eq!(subjects(&root), "three\none\ninit\n");
    assert!(!root.join("two.txt").exists());
    assert_eq!(fs::read_to_string(root.join(".gitkeep")).unwrap(), "wip\n");
}

/// Checking out `upstream` would silently overwrite a local ignored file, and
/// ignored files are never included in WIP commits.
#[tokio::test]
async fn an_ignored_file_the_upstream_adds_is_refused_before_anything_moves() {
    if !has_git() {
        return;
    }

    let (_dir, root) = diverged_repo("1\n2\n3\n4\n5\n", "one\n2\n3\n4\n5\n", "1\n2\n3\n4\nfive\n");
    git(&root, &["checkout", "-q", "upstream"]);
    fs::write(root.join("settings.local.toml"), "upstream\n").unwrap();
    git(&root, &["add", "settings.local.toml"]);
    git(&root, &["commit", "-qm", "track settings"]);
    git(&root, &["checkout", "-q", "feature"]);
    fs::write(root.join(".git/info/exclude"), "settings.local.toml\n").unwrap();
    fs::write(root.join("settings.local.toml"), "mine\n").unwrap();
    let before = git(&root, &["rev-parse", "HEAD"]);

    let message = rebase_refusal(&root, &json!({"upstream": "upstream"})).await;

    assert_eq!(
        message,
        "The rebase would overwrite local ignored files added by the upstream: \
         settings.local.toml. Move or remove them first."
    );
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), before);
    assert_eq!(
        fs::read_to_string(root.join("settings.local.toml")).unwrap(),
        "mine\n"
    );
}

/// The completeness check sees only `one` and `side`; the merge commit joining
/// them has no todo line.
#[tokio::test]
async fn a_todo_over_a_merge_is_refused_before_anything_moves() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    git(&root, &["branch", "base"]);
    git(&root, &["checkout", "-qb", "side"]);
    fs::write(root.join("side.txt"), "side\n").unwrap();
    git(&root, &["add", "side.txt"]);
    git(&root, &["commit", "-qm", "side"]);
    git(&root, &["checkout", "-qb", "feature", "base"]);
    fs::write(root.join("one.txt"), "one\n").unwrap();
    git(&root, &["add", "one.txt"]);
    git(&root, &["commit", "-qm", "one"]);
    git(&root, &[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "merge side",
        "side",
    ]);
    let before = git(&root, &["rev-parse", "HEAD"]);

    let message = rebase_refusal(
        &root,
        &json!({
            "upstream": "base",
            "todo": [
                {"commit": "side", "action": "pick"},
                {"commit": "HEAD^1", "action": "pick"},
            ],
        }),
    )
    .await;

    assert!(
        message.starts_with(
            "The commits being replayed include merge commits, which `todo` cannot preserve: "
        ),
        "got: {message}"
    );
    assert!(message.contains("(merge side)"), "got: {message}");
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), before);
}

/// With `conflict-marker-size=12`, 12-character conflict markers are detected
/// instead of treated as content.
#[tokio::test]
async fn resolving_refuses_markers_of_the_configured_size() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(
        root.join(".gitattributes"),
        "a.txt conflict-marker-size=12\n",
    )
    .unwrap();
    fs::write(root.join("a.txt"), "one\n").unwrap();
    git(&root, &["add", ".gitattributes", "a.txt"]);
    git(&root, &["commit", "-qm", "add a.txt"]);
    git(&root, &["branch", "upstream"]);
    git(&root, &["checkout", "-qb", "feature"]);
    fs::write(root.join("a.txt"), "feature\n").unwrap();
    git(&root, &["commit", "-qam", "feature change"]);
    git(&root, &["checkout", "-q", "upstream"]);
    fs::write(root.join("a.txt"), "upstream\n").unwrap();
    git(&root, &["commit", "-qam", "upstream change"]);
    git(&root, &["checkout", "-q", "feature"]);
    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;
    let conflicted = fs::read_to_string(root.join("a.txt")).unwrap();
    assert!(conflicted.starts_with("<<<<<<<<<<<< "), "got: {conflicted}");

    let refused = run_outcome(
        ctx(&root),
        tool("git_resolve", &json!({"paths": ["a.txt"]})),
    )
    .await;

    let Outcome::Error { message, .. } = refused else {
        panic!("expected the marked file to be refused, got {refused:?}");
    };
    assert_eq!(
        message,
        "Conflict markers remain in: a.txt. Remove them first, or set `take` to `ours` or \
         `theirs`."
    );
}

/// Upstream renames a tracked file to a locally ignored path.
/// Without `--no-renames`, git reports a rename rather than an addition, but
/// checkout still overwrites the ignored file.
#[tokio::test]
async fn an_ignored_file_at_an_upstream_rename_destination_is_refused() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("settings.example.toml"), "example = true\n").unwrap();
    git(&root, &["add", "settings.example.toml"]);
    git(&root, &["commit", "-qm", "add example settings"]);
    git(&root, &["branch", "upstream"]);
    git(&root, &["checkout", "-qb", "feature"]);
    fs::write(root.join("feature.txt"), "feature\n").unwrap();
    git(&root, &["add", "feature.txt"]);
    git(&root, &["commit", "-qm", "feature change"]);
    git(&root, &["checkout", "-q", "upstream"]);
    git(&root, &[
        "mv",
        "settings.example.toml",
        "settings.local.toml",
    ]);
    git(&root, &["commit", "-qm", "rename settings"]);
    git(&root, &["checkout", "-q", "feature"]);
    fs::write(root.join(".git/info/exclude"), "settings.local.toml\n").unwrap();
    fs::write(root.join("settings.local.toml"), "mine\n").unwrap();
    let before = git(&root, &["rev-parse", "HEAD"]);

    let message = rebase_refusal(&root, &json!({"upstream": "upstream"})).await;

    assert_eq!(
        message,
        "The rebase would overwrite local ignored files added by the upstream: \
         settings.local.toml. Move or remove them first."
    );
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), before);
    assert_eq!(
        fs::read_to_string(root.join("settings.local.toml")).unwrap(),
        "mine\n"
    );
}

/// The uncommitted edit matches an earlier upstream commit that a later
/// upstream commit reverted.
/// Without `--reapply-cherry-picks`, git treats the WIP commit as already
/// upstream and skips it.
#[tokio::test]
async fn uncommitted_edit_matching_reverted_upstream_commit_survives() {
    if !has_git() {
        return;
    }

    let (_dir, root) = init_repo();
    fs::write(root.join("a.txt"), "flag = false\n").unwrap();
    git(&root, &["add", "a.txt"]);
    git(&root, &["commit", "-qm", "add flag"]);
    git(&root, &["branch", "upstream"]);
    git(&root, &["checkout", "-qb", "feature"]);
    fs::write(root.join("feature.txt"), "feature\n").unwrap();
    git(&root, &["add", "feature.txt"]);
    git(&root, &["commit", "-qm", "feature change"]);
    git(&root, &["checkout", "-q", "upstream"]);
    fs::write(root.join("a.txt"), "flag = true\n").unwrap();
    git(&root, &["commit", "-qam", "enable flag"]);
    fs::write(root.join("a.txt"), "flag = false\n").unwrap();
    git(&root, &["commit", "-qam", "revert enable flag"]);
    git(&root, &["checkout", "-q", "feature"]);
    fs::write(root.join("a.txt"), "flag = true\n").unwrap();

    run_ok(
        ctx(&root),
        tool("git_rebase", &json!({"upstream": "upstream"})),
    )
    .await;

    assert!(!rebase_in_progress(&root));
    assert_eq!(
        subjects(&root),
        "feature change\nrevert enable flag\nenable flag\nadd flag\ninit\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "flag = true\n"
    );
    assert_eq!(git(&root, &["diff", "--name-only"]), "a.txt\n");
}
