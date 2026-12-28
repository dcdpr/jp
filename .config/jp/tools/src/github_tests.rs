use serde_json::json;

use super::*;
use crate::tests::test_support::context;

fn tool(name: &str, arguments: &Value, options: &Value) -> Tool {
    serde_json::from_value(json!({
        "name": name,
        "arguments": arguments,
        "options": options,
    }))
    .unwrap()
}

fn repository(owner: &str, name: &str) -> Repository {
    Repository {
        owner: owner.to_owned(),
        name: name.to_owned(),
    }
}

#[test]
fn parse_accepts_standard_owner_repo() {
    assert_eq!(
        Repository::parse("Swatinem/rust-cache"),
        Some(repository("Swatinem", "rust-cache"))
    );
}

#[test]
fn parse_rejects_malformed_shapes() {
    assert_eq!(Repository::parse(""), None);
    assert_eq!(Repository::parse("owner"), None);
    assert_eq!(Repository::parse("/repo"), None);
    assert_eq!(Repository::parse("owner/"), None);
    assert_eq!(Repository::parse("owner/repo/extra"), None);
}

#[test]
fn repository_displays_as_owner_repo() {
    assert_eq!(
        repository("Swatinem", "rust-cache").to_string(),
        "Swatinem/rust-cache"
    );
}

#[test]
fn requested_prefers_the_argument_over_the_option() {
    let t = tool(
        "github_issues",
        &json!({ "repository": "Swatinem/rust-cache" }),
        &json!({ "repository": "acme/widgets" }),
    );

    assert_eq!(
        Repository::requested(&t).unwrap(),
        repository("Swatinem", "rust-cache")
    );
}

#[test]
fn requested_uses_the_option_when_the_argument_is_absent() {
    let t = tool(
        "github_issues",
        &json!({}),
        &json!({ "repository": "acme/widgets" }),
    );

    assert_eq!(
        Repository::requested(&t).unwrap(),
        repository("acme", "widgets")
    );
}

#[test]
fn requested_uses_the_option_when_the_argument_is_empty() {
    // The tool definitions declare `default = ""`, so an omitted argument can
    // arrive as an empty string.
    let t = tool(
        "github_issues",
        &json!({ "repository": "" }),
        &json!({ "repository": "acme/widgets" }),
    );

    assert_eq!(
        Repository::requested(&t).unwrap(),
        repository("acme", "widgets")
    );
}

#[test]
fn requested_rejects_a_malformed_argument() {
    let t = tool(
        "github_issues",
        &json!({ "repository": "owner/repo/extra" }),
        &json!({ "repository": "acme/widgets" }),
    );

    assert_eq!(
        Repository::requested(&t).unwrap_err().to_string(),
        "`repository` must be in the form of <owner>/<repo>"
    );
}

#[test]
fn configured_rejects_a_malformed_option() {
    let t = tool(
        "github_issues",
        &json!({}),
        &json!({ "repository": "https://github.com/acme/widgets" }),
    );

    assert_eq!(
        Repository::configured(&t).unwrap_err().to_string(),
        "`conversation.tools.github_issues.options.repository` must be in the form of \
         <owner>/<repo>, got `\"https://github.com/acme/widgets\"`."
    );
}

#[test]
fn configured_rejects_a_non_string_option() {
    let t = tool("github_issues", &json!({}), &json!({ "repository": 42 }));

    assert_eq!(
        Repository::configured(&t).unwrap_err().to_string(),
        "`conversation.tools.github_issues.options.repository` must be in the form of \
         <owner>/<repo>, got `42`."
    );
}

#[tokio::test]
async fn a_read_tool_without_a_repository_names_the_option_to_set() {
    let t = tool("github_issues", &json!({}), &json!({}));

    assert_eq!(
        run(context("/tmp"), t).await.unwrap_err().to_string(),
        "No default GitHub repository is configured. Set \
         `conversation.tools.github_issues.options.repository` to `<owner>/<repo>`. For a \
         conversation that predates this setting, pass `--cfg \
         conversation.tools.github_issues.options.repository=<owner>/<repo>`."
    );
}

/// `github_pr_edit` declares no `repository` parameter, so an argument by that
/// name must not choose which repository is written to.
#[tokio::test]
async fn a_write_tool_ignores_a_repository_argument() {
    // No `title` or `description`, so if the argument were accepted, the tool
    // would reject the empty edit instead of sending a request to GitHub.
    let t = tool(
        "github_pr_edit",
        &json!({ "pull_number": 1, "repository": "acme/widgets" }),
        &json!({}),
    );

    assert_eq!(
        run(context("/tmp"), t).await.unwrap_err().to_string(),
        "No default GitHub repository is configured. Set \
         `conversation.tools.github_pr_edit.options.repository` to `<owner>/<repo>`. For a \
         conversation that predates this setting, pass `--cfg \
         conversation.tools.github_pr_edit.options.repository=<owner>/<repo>`."
    );
}
