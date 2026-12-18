use camino_tempfile::tempdir;
use jp_tool::{Action, Context};
use serde_json::{Map, Value, json};

use super::*;

/// A `list_files` invocation carrying the given `suppress` option value.
fn list_files_with_suppress(root: &camino::Utf8Path, suppress: Value) -> (Context, Tool) {
    let ctx = Context {
        root: root.to_path_buf(),
        action: Action::Run,
        access: None,
        workspace_id: "test".into(),
        conversation_id: "test".into(),
    };
    let tool = Tool {
        name: "fs_list_files".to_owned(),
        arguments: Map::new(),
        answers: Map::new(),
        options: Map::from_iter([("suppress".to_owned(), suppress)]),
    };

    (ctx, tool)
}

#[tokio::test]
async fn a_non_array_suppress_option_fails_the_invocation() {
    // A malformed `suppress` value fails the invocation at the dispatcher rather
    // than degrading to "suppress nothing", which would hand over the very paths
    // the option names.
    // `Tool::option_or` degrades exactly that way, so reading this option through
    // it satisfies every other test while breaking the guarantee; only driving
    // `run` itself catches that.
    let tmp = tempdir().unwrap();
    std::fs::write(tmp.path().join("a.txt"), "").unwrap();

    let (ctx, tool) = list_files_with_suppress(tmp.path(), json!("oops"));
    let err = run(ctx, tool).await.expect_err("expected a hard failure");

    assert!(
        err.to_string()
            .starts_with("Invalid `suppress` option for tool 'fs_list_files'"),
        "unexpected error: {err}"
    );
}

#[tokio::test]
async fn an_object_suppress_option_fails_the_invocation() {
    let tmp = tempdir().unwrap();
    std::fs::write(tmp.path().join("a.txt"), "").unwrap();

    let (ctx, tool) = list_files_with_suppress(tmp.path(), json!({"paths": [".git/"]}));
    let err = run(ctx, tool).await.expect_err("expected a hard failure");

    assert!(
        err.to_string()
            .starts_with("Invalid `suppress` option for tool 'fs_list_files'"),
        "unexpected error: {err}"
    );
}

#[tokio::test]
async fn an_unparseable_suppress_pattern_fails_the_invocation() {
    // The value deserializes but the glob does not compile: the other half of
    // the same "never silently suppress nothing" guarantee, checked through the
    // dispatcher rather than against `suppress_matcher` directly.
    let tmp = tempdir().unwrap();
    std::fs::write(tmp.path().join("a.txt"), "").unwrap();

    let (ctx, tool) = list_files_with_suppress(tmp.path(), json!(["{unclosed"]));
    let err = run(ctx, tool).await.expect_err("expected a hard failure");

    assert!(
        err.to_string().contains("{unclosed"),
        "pattern not named: {err}"
    );
}

/// Run the read tool `name` against `root` with `arguments`, returning what it
/// printed.
async fn read_tool(root: &camino::Utf8Path, name: &str, arguments: Value) -> String {
    let ctx = Context {
        root: root.to_path_buf(),
        action: Action::Run,
        access: None,
        workspace_id: "test".into(),
        conversation_id: "test".into(),
    };
    let Value::Object(arguments) = arguments else {
        unreachable!("arguments are an object")
    };
    let tool = Tool {
        name: name.to_owned(),
        arguments,
        answers: Map::new(),
        options: Map::new(),
    };

    run(ctx, tool).await.unwrap().unwrap_content()
}

/// An empty selector reads as the model leaving it out, not as selecting
/// nothing: a listing or search of nothing comes back empty, which reads as the
/// workspace having no such files.
#[tokio::test]
async fn an_empty_selector_selects_the_whole_workspace() {
    let tmp = tempdir().unwrap();
    std::fs::write(tmp.path().join("a.txt"), "needle").unwrap();
    std::fs::write(tmp.path().join("b.md"), "needle").unwrap();

    assert_eq!(
        read_tool(
            tmp.path(),
            "fs_list_files",
            json!({ "prefixes": [], "extensions": [] })
        )
        .await,
        read_tool(tmp.path(), "fs_list_files", json!({})).await,
    );
    assert_eq!(
        read_tool(
            tmp.path(),
            "fs_grep_files",
            json!({ "pattern": "needle", "paths": [] })
        )
        .await,
        read_tool(tmp.path(), "fs_grep_files", json!({ "pattern": "needle" })).await,
    );
    assert_eq!(
        read_tool(tmp.path(), "fs_grep_files", json!({ "pattern": "needle" })).await,
        "a.txt (1 matches)\n1:needle\nb.md (1 matches)\n1:needle\n",
    );
}

#[tokio::test]
async fn a_valid_suppress_option_is_accepted() {
    let tmp = tempdir().unwrap();
    std::fs::write(tmp.path().join("a.txt"), "").unwrap();

    let (ctx, tool) = list_files_with_suppress(tmp.path(), json!([".git/", "**/target/"]));

    assert!(run(ctx, tool).await.is_ok());
}
