use std::fmt;

use serde_json::Value;

use crate::{
    Context, Error, Result, Tool,
    util::{ToolResult, unknown_tool},
};

mod changed_files;
mod commit;
mod create_issue_bug;
mod create_issue_enhancement;
mod create_issue_rfd_tracking;
mod issues;
mod pr_checks;
mod pr_commits;
mod pr_diff;
mod pr_edit;
mod pr_reviews;
mod pulls;
mod repo;
mod review;

use commit::github_commit;
use create_issue_bug::github_create_issue_bug;
use create_issue_enhancement::github_create_issue_enhancement;
use create_issue_rfd_tracking::github_create_issue_rfd_tracking;
use issues::github_issues;
use pr_checks::github_pr_checks;
use pr_commits::github_pr_commits;
use pr_diff::github_pr_diff;
use pr_edit::github_pr_edit;
use pr_reviews::github_pr_reviews;
use pulls::github_pulls;
use repo::{github_code_search, github_list_files, github_read_file};
use review::{github_pr_review_add_comment, github_pr_review_add_reply};

/// Tool-level state filter for `github_issues` and `github_pulls`.
///
/// The underlying GitHub API supports `all` too, but exposing it explicitly is
/// redundant — leaving the parameter unspecified at the tool boundary already
/// means "both open and closed".
/// Both tools map `None` to [`jp_github::params::State::All`] internally.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Open,
    Closed,
}

/// A GitHub repository, displayed as `owner/repo`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Repository {
    owner: String,
    name: String,
}

impl Repository {
    /// Parse a repository of the form `owner/repo`.
    ///
    /// Returns `None` for malformed shapes (`owner/repo/extra`, `/repo`,
    /// `owner/`, `owner`), which would otherwise interpolate into GitHub API
    /// paths and surface as opaque 404s.
    fn parse(value: &str) -> Option<Self> {
        let (owner, name) = value.split_once('/')?;
        if owner.is_empty() || name.is_empty() || name.contains('/') {
            return None;
        }

        Some(Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    /// Read the repository from the `repository` argument, falling back to the
    /// `repository` tool option when the argument is omitted.
    fn requested(t: &Tool) -> Result<Self> {
        let Some(value) = t.opt_or_empty::<String>("repository")? else {
            return Self::configured(t);
        };

        Self::parse(&value)
            .ok_or("`repository` must be in the form of <owner>/<repo>")
            .map_err(Into::into)
    }

    /// Read the repository from the `repository` tool option, ignoring any
    /// `repository` argument.
    ///
    /// # Errors
    ///
    /// Returns an error if the option is unset or malformed.
    fn configured(t: &Tool) -> Result<Self> {
        let key = format!("conversation.tools.{}.options.repository", t.name);

        match t.options.get("repository") {
            None | Some(Value::Null) => Err(format!(
                "No default GitHub repository is configured. Set `{key}` to `<owner>/<repo>`."
            )
            .into()),
            Some(value) => value
                .as_str()
                .and_then(Self::parse)
                .ok_or_else(|| {
                    format!("`{key}` must be in the form of <owner>/<repo>, got `{value}`.")
                })
                .map_err(Into::into),
        }
    }
}

impl fmt::Display for Repository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

#[allow(clippy::too_many_lines, reason = "flat dispatch table")]
pub async fn run(ctx: Context, t: Tool) -> ToolResult {
    match t.name.trim_start_matches("github_") {
        "issues" => github_issues(
            Repository::requested(&t)?,
            t.opt_or_empty("number")?,
            t.opt("state")?,
            t.opt("page")?,
        )
        .await
        .map(Into::into),

        "create_issue_bug" => github_create_issue_bug(
            &Repository::configured(&t)?,
            t.req("title")?,
            t.req("description")?,
            t.req("expected_behavior")?,
            t.req("actual_behavior")?,
            t.req("complexity")?,
            t.opt("reproduce")?,
            t.opt("proposed_solution")?,
            t.opt("tasks")?,
            t.opt("resource_links")?,
            t.opt("labels")?,
            t.opt_or_empty("assignees")?,
        )
        .await
        .map(Into::into),

        "create_issue_enhancement" => github_create_issue_enhancement(
            &Repository::configured(&t)?,
            t.req("title")?,
            t.req("description")?,
            t.req("context")?,
            t.req("complexity")?,
            t.opt("alternatives")?,
            t.opt("proposed_implementation")?,
            t.opt("tasks")?,
            t.opt("resource_links")?,
            t.opt("labels")?,
            t.opt_or_empty("assignees")?,
        )
        .await
        .map(Into::into),

        "create_issue_rfd_tracking" => github_create_issue_rfd_tracking(
            &Repository::configured(&t)?,
            t.req("rfd_number")?,
            t.req("rfd_title")?,
            t.req("rfd_slug")?,
            t.req("tasks")?,
        )
        .await
        .map(Into::into),

        "pulls" => github_pulls(
            Repository::requested(&t)?,
            t.opt("number")?,
            t.opt("state")?,
            t.opt("page")?,
        )
        .await
        .map(Into::into),

        "pr_diff" => github_pr_diff(
            Repository::requested(&t)?,
            t.req("number")?,
            t.opt("files")?,
            t.opt("page")?,
        )
        .await
        .map(Into::into),

        "pr_edit" => {
            github_pr_edit(
                ctx,
                &Repository::configured(&t)?,
                t.req("pull_number")?,
                t.opt("title")?,
                t.opt("description")?,
            )
            .await
        }

        "pr_commits" => {
            github_pr_commits(Repository::requested(&t)?, t.req("number")?, t.opt("page")?)
                .await
                .map(Into::into)
        }

        "pr_checks" => github_pr_checks(
            Repository::requested(&t)?,
            t.req("number")?,
            t.opt_or_empty("job")?,
        )
        .await
        .map(Into::into),

        "pr_reviews" => {
            github_pr_reviews(Repository::requested(&t)?, t.req("number")?, t.opt("page")?)
                .await
                .map(Into::into)
        }

        "commit" => github_commit(
            Repository::requested(&t)?,
            t.req("ref")?,
            t.opt("files")?,
            t.opt("page")?,
        )
        .await
        .map(Into::into),

        "pr_review_add_comment" => {
            github_pr_review_add_comment(
                ctx,
                &Repository::configured(&t)?,
                t.req("pull_number")?,
                t.req("path")?,
                t.req("line")?,
                t.req("body")?,
                t.opt("side")?,
                t.opt("start_line")?,
                t.opt("start_side")?,
            )
            .await
        }

        "pr_review_add_reply" => {
            github_pr_review_add_reply(
                ctx,
                &Repository::configured(&t)?,
                t.req("pull_number")?,
                t.req("comment_id")?,
                t.req("body")?,
            )
            .await
        }

        "code_search" => github_code_search(Repository::requested(&t)?, t.req("query")?)
            .await
            .map(Into::into),

        "read_file" => github_read_file(
            Repository::requested(&t)?,
            t.opt_or_empty("ref")?,
            t.req("path")?,
            t.opt("start_line")?,
            t.opt("end_line")?,
        )
        .await
        .map(Into::into),

        "list_files" => github_list_files(
            Repository::requested(&t)?,
            t.opt_or_empty("ref")?,
            t.opt_or_empty("path")?,
        )
        .await
        .map(Into::into),

        _ => unknown_tool(t),
    }
}

/// Initialize the GitHub client with a token, verifying it works.
///
/// Use this for tools that act as a user (`create_issue_*`, `pr_review_*`,
/// `pr_edit`).
/// Verification calls `GET /user`, which rejects GitHub App installation tokens
/// (such as `GITHUB_TOKEN` in GitHub Actions).
/// For a read-only tool whose endpoint requires authentication, check
/// [`read_token`] and call [`auth_optional`] instead.
async fn auth() -> Result<()> {
    let token = read_token().ok_or(
        "unable to get auth token. Set `JP_GITHUB_TOKEN` or `GITHUB_TOKEN` to a valid token.",
    )?;

    let octocrab = jp_github::Octocrab::builder()
        .personal_token(token)
        .build()
        .map_err(|err| format!("unable to create github client: {err:#}"))?;

    jp_github::initialise(octocrab);

    if jp_github::instance().current().user().await.is_err() {
        return Err(
            "Unable to authenticate with github. This might be because the token is expired. \
             Either set `JP_GITHUB_TOKEN` or `GITHUB_TOKEN` to a valid token."
                .into(),
        );
    }

    Ok(())
}

/// Initialize the GitHub client, falling back to anonymous access when no token
/// is set.
///
/// Use this for read-only tools that work against public repos without auth.
/// Anonymous requests get GitHub's 60-req/hour rate limit; the authenticated
/// limit is 5000/hour.
/// We do not verify the token here — the real request will surface a 401 if
/// the token is bad, which is a better signal than a generic "can't
/// authenticate" message.
async fn auth_optional() -> Result<()> {
    let mut builder = jp_github::Octocrab::builder();
    if let Some(token) = read_token() {
        builder = builder.personal_token(token);
    }

    let octocrab = builder
        .build()
        .map_err(|err| format!("unable to create github client: {err:#}"))?;

    jp_github::initialise(octocrab);
    Ok(())
}

fn read_token() -> Option<String> {
    // Filter each variable individually so an empty primary value doesn't
    // shadow a valid fallback. CI configs that set `JP_GITHUB_TOKEN=""`
    // alongside a real `GITHUB_TOKEN` should still authenticate.
    fn non_empty(name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|t| !t.is_empty())
    }

    non_empty("JP_GITHUB_TOKEN").or_else(|| non_empty("GITHUB_TOKEN"))
}

fn handle_404(error: jp_github::Error, msg: impl Into<String>) -> Error {
    match error {
        jp_github::Error::GitHub { source, .. } if source.status_code.as_u16() == 404 => {
            msg.into().into()
        }
        _ => Box::new(error) as Error,
    }
}

#[cfg(test)]
#[path = "github_tests.rs"]
mod tests;
