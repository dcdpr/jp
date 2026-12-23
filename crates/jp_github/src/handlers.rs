use serde::Serialize;
use serde_json::Value;

use crate::{Error, GitHubError, Octocrab, Page, Result, StatusCode, models, params};

pub struct CurrentHandler {
    pub(crate) client: Octocrab,
}

impl CurrentHandler {
    pub async fn user(&self) -> Result<models::User> {
        self.client.get_json("/user", &[]).await
    }
}

pub struct IssuesHandler {
    pub(crate) client: Octocrab,
    pub(crate) owner: String,
    pub(crate) repo: String,
}

impl IssuesHandler {
    pub async fn get(&self, number: u64) -> Result<models::issues::Issue> {
        self.client
            .get_json(
                &format!("/repos/{}/{}/issues/{number}", self.owner, self.repo),
                &[],
            )
            .await
    }

    #[must_use]
    pub fn list(&self) -> IssueListBuilder {
        IssueListBuilder {
            client: self.client.clone(),
            owner: self.owner.clone(),
            repo: self.repo.clone(),
            state: params::State::Open,
            page: 1,
            per_page: 30,
        }
    }

    #[must_use]
    pub fn create(&self, title: &str) -> IssueCreateBuilder {
        IssueCreateBuilder {
            client: self.client.clone(),
            owner: self.owner.clone(),
            repo: self.repo.clone(),
            title: title.to_owned(),
            body: None,
            labels: None,
            assignees: None,
        }
    }

    #[must_use]
    pub fn list_labels_for_repo(&self) -> RepoLabelsListBuilder {
        RepoLabelsListBuilder {
            client: self.client.clone(),
            owner: self.owner.clone(),
            repo: self.repo.clone(),
            per_page: 100,
        }
    }

    /// Begin building a single-page fetch of conversation comments for an issue
    /// or pull request.
    ///
    /// Returns a single page rather than auto-paginating; callers that need to
    /// step through long threads pass an explicit `page`.
    /// This keeps responses bounded for LLM consumption — long discussions
    /// would otherwise blow the context window.
    #[must_use]
    pub fn list_comments(&self, number: u64) -> IssueCommentListBuilder {
        IssueCommentListBuilder {
            client: self.client.clone(),
            owner: self.owner.clone(),
            repo: self.repo.clone(),
            number,
            page: 1,
            per_page: 30,
        }
    }
}

pub struct IssueCommentListBuilder {
    pub(crate) client: Octocrab,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) number: u64,
    pub(crate) page: u64,
    pub(crate) per_page: u8,
}

impl IssueCommentListBuilder {
    /// Set the 1-indexed page number to fetch.
    /// Defaults to 1.
    #[must_use]
    pub const fn page(mut self, page: u64) -> Self {
        self.page = page;
        self
    }

    /// Set the number of comments per page (max 100 enforced by GitHub).
    /// Defaults to 30.
    #[must_use]
    pub const fn per_page(mut self, per_page: u8) -> Self {
        self.per_page = per_page;
        self
    }

    pub async fn send(self) -> Result<Vec<models::issues::Comment>> {
        let query = vec![
            ("per_page".to_owned(), self.per_page.to_string()),
            ("page".to_owned(), self.page.to_string()),
        ];

        self.client
            .get_json(
                &format!(
                    "/repos/{}/{}/issues/{}/comments",
                    self.owner, self.repo, self.number
                ),
                &query,
            )
            .await
    }
}

pub struct IssueListBuilder {
    pub(crate) client: Octocrab,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) state: params::State,
    pub(crate) page: u64,
    pub(crate) per_page: u8,
}

impl IssueListBuilder {
    /// Filter the list by state.
    /// Defaults to `Open`, matching GitHub's own default for this endpoint.
    #[must_use]
    pub const fn state(mut self, state: params::State) -> Self {
        self.state = state;
        self
    }

    /// Set the 1-indexed page number to fetch.
    /// Defaults to 1.
    #[must_use]
    pub const fn page(mut self, page: u64) -> Self {
        self.page = page;
        self
    }

    #[must_use]
    pub const fn per_page(mut self, per_page: u8) -> Self {
        self.per_page = per_page;
        self
    }

    /// Fetch a single page of issues.
    ///
    /// Deliberately does not auto-paginate: callers may be pointed at an
    /// arbitrary repository, and walking every page of `rust-lang/rust` (for
    /// example) would blow rate limits and any reasonable response budget.
    /// Use [`Self::page`] to step through the list.
    pub async fn send(self) -> Result<Vec<models::issues::Issue>> {
        let query = vec![
            ("state".to_owned(), self.state.as_str().to_owned()),
            ("per_page".to_owned(), self.per_page.to_string()),
            ("page".to_owned(), self.page.to_string()),
        ];

        self.client
            .get_json(
                &format!("/repos/{}/{}/issues", self.owner, self.repo),
                &query,
            )
            .await
    }
}

pub struct IssueCreateBuilder {
    pub(crate) client: Octocrab,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) title: String,
    pub(crate) body: Option<String>,
    pub(crate) labels: Option<Vec<String>>,
    pub(crate) assignees: Option<Vec<String>>,
}

impl IssueCreateBuilder {
    #[must_use]
    pub fn body(mut self, body: &str) -> Self {
        self.body = Some(body.to_owned());
        self
    }

    #[must_use]
    pub fn labels(mut self, labels: Option<Vec<String>>) -> Self {
        self.labels = labels;
        self
    }

    #[must_use]
    pub fn assignees(mut self, assignees: Option<Vec<String>>) -> Self {
        self.assignees = assignees;
        self
    }

    pub async fn send(self) -> Result<models::issues::Issue> {
        #[derive(Serialize)]
        struct CreateIssueBody {
            title: String,
            #[serde(skip_serializing_if = "Option::is_none")]
            body: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            labels: Option<Vec<String>>,
            #[serde(skip_serializing_if = "Option::is_none")]
            assignees: Option<Vec<String>>,
        }

        let body = CreateIssueBody {
            title: self.title,
            body: self.body,
            labels: self.labels,
            assignees: self.assignees,
        };

        self.client
            .post_json(
                &format!("/repos/{}/{}/issues", self.owner, self.repo),
                &body,
            )
            .await
    }
}

pub struct RepoLabelsListBuilder {
    pub(crate) client: Octocrab,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) per_page: u8,
}

impl RepoLabelsListBuilder {
    pub async fn send(self) -> Result<Page<models::Label>> {
        let items = self
            .client
            .get_paginated(
                &format!("/repos/{}/{}/labels", self.owner, self.repo),
                vec![],
                self.per_page,
            )
            .await?;

        Ok(Page::new(items))
    }
}

pub struct PullsHandler {
    pub(crate) client: Octocrab,
    pub(crate) owner: String,
    pub(crate) repo: String,
}

impl PullsHandler {
    pub async fn get(&self, number: u64) -> Result<models::pulls::PullRequest> {
        self.client
            .get_json(
                &format!("/repos/{}/{}/pulls/{number}", self.owner, self.repo),
                &[],
            )
            .await
    }

    /// Begin building an edit of a pull request's title and description.
    ///
    /// Only the fields set on the builder are sent; GitHub leaves the others
    /// unchanged.
    #[must_use]
    pub fn update(&self, number: u64) -> PullUpdateBuilder {
        PullUpdateBuilder {
            client: self.client.clone(),
            owner: self.owner.clone(),
            repo: self.repo.clone(),
            number,
            title: None,
            body: None,
        }
    }

    /// Begin building a single-page fetch of the files changed in a pull
    /// request.
    ///
    /// Like the other list builders, this returns a single page rather than
    /// auto-paginating — callers that need to walk every file step through
    /// pages explicitly.
    /// Keeps responses bounded for arbitrary repositories.
    #[must_use]
    pub fn list_files(&self, number: u64) -> PullFilesListBuilder {
        PullFilesListBuilder {
            client: self.client.clone(),
            owner: self.owner.clone(),
            repo: self.repo.clone(),
            number,
            page: 1,
            per_page: 30,
        }
    }

    /// Begin building a single-page fetch of the commits on a pull request.
    ///
    /// Like the other list builders, returns a single page rather than
    /// auto-paginating; callers step through pages explicitly.
    #[must_use]
    pub fn list_commits(&self, number: u64) -> PullCommitsListBuilder {
        PullCommitsListBuilder {
            client: self.client.clone(),
            owner: self.owner.clone(),
            repo: self.repo.clone(),
            number,
            page: 1,
            per_page: 30,
        }
    }

    /// Fetch a pull request as a unified diff.
    ///
    /// Sends `Accept: application/vnd.github.diff` to the same endpoint as
    /// `get`, getting the diff text instead of JSON metadata.
    pub async fn diff(&self, number: u64) -> Result<String> {
        self.client
            .get_with_accept(
                &format!("/repos/{}/{}/pulls/{number}", self.owner, self.repo),
                "application/vnd.github.diff",
            )
            .await
    }

    /// Fetch every inline review comment on a pull request, including pending
    /// review comments authored by the current user.
    ///
    /// Returns the comments of [`Self::fetch_review_threads`] as one flat list,
    /// with at most the first 100 comments of each thread.
    pub async fn fetch_review_comments(
        &self,
        number: u64,
    ) -> Result<Vec<models::pulls::ReviewComment>> {
        let threads = self.fetch_review_threads(number).await?;

        Ok(threads.into_iter().flat_map(|t| t.comments).collect())
    }

    /// Fetch every review thread on a pull request, including resolved and
    /// outdated threads, and pending comments authored by the current user.
    ///
    /// Uses GraphQL `pullRequest.reviewThreads`, which requires an
    /// authenticated client.
    /// REST does not expose threads or their resolved state, and returns null
    /// line anchors for pending comments.
    ///
    /// Each thread carries at most its first 100 comments.
    /// Compare [`ReviewThread::comments_count`] with the number of returned
    /// comments to detect a longer thread.
    ///
    /// [`ReviewThread::comments_count`]: models::pulls::ReviewThread::comments_count
    pub async fn fetch_review_threads(
        &self,
        number: u64,
    ) -> Result<Vec<models::pulls::ReviewThread>> {
        let mut threads = vec![];
        let mut cursor = None;

        loop {
            let response = self.review_threads_page(number, cursor.as_deref()).await?;
            let page = response.pointer("/data/repository/pullRequest/reviewThreads");

            let nodes = page.and_then(|p| p.get("nodes")).and_then(Value::as_array);
            threads.extend(nodes.into_iter().flatten().map(parse_review_thread_node));

            cursor = page.and_then(next_cursor);
            if cursor.is_none() {
                return Ok(threads);
            }
        }
    }

    /// Fetch the raw GraphQL response for up to 100 review threads following
    /// the `after` cursor.
    async fn review_threads_page(&self, number: u64, after: Option<&str>) -> Result<Value> {
        // `opener` selects the diff hunk of the first comment only: every reply
        // repeats the same hunk.
        let query = indoc::indoc! {"
            query Reviews($owner: String!, $name: String!, $number: Int!, $after: String) {
              repository(owner: $owner, name: $name) {
                pullRequest(number: $number) {
                  reviewThreads(first: 100, after: $after) {
                    pageInfo { hasNextPage endCursor }
                    nodes {
                      path
                      subjectType
                      isResolved
                      isOutdated
                      line
                      startLine
                      originalLine
                      originalStartLine
                      diffSide
                      startDiffSide
                      opener: comments(first: 1) {
                        nodes { diffHunk }
                      }
                      comments(first: 100) {
                        totalCount
                        nodes {
                          fullDatabaseId
                          path
                          state
                          outdated
                          line
                          startLine
                          originalLine
                          originalStartLine
                          body
                          createdAt
                          author { login }
                          replyTo { fullDatabaseId }
                          pullRequestReview { fullDatabaseId }
                        }
                      }
                    }
                  }
                }
              }
            }
        "};

        let body = serde_json::json!({
            "query": query,
            "variables": {
                "owner": self.owner,
                "name": self.repo,
                "number": number,
                "after": after,
            },
        });

        self.client.graphql(&body).await
    }

    #[must_use]
    pub fn list(&self) -> PullListBuilder {
        PullListBuilder {
            client: self.client.clone(),
            owner: self.owner.clone(),
            repo: self.repo.clone(),
            state: params::State::Open,
            page: 1,
            per_page: 30,
        }
    }

    /// List all reviews on a pull request.
    pub async fn list_reviews(&self, number: u64) -> Result<Page<models::pulls::Review>> {
        let items = self
            .client
            .get_paginated(
                &format!("/repos/{}/{}/pulls/{number}/reviews", self.owner, self.repo),
                vec![],
                100,
            )
            .await?;

        Ok(Page::new(items))
    }

    /// Delete a pending review on a pull request.
    ///
    /// GitHub only permits deletion while the review is in `PENDING` state.
    pub async fn delete_review(&self, number: u64, review_id: u64) -> Result<()> {
        self.client
            .delete_no_content(&format!(
                "/repos/{}/{}/pulls/{number}/reviews/{review_id}",
                self.owner, self.repo,
            ))
            .await
    }

    /// Begin building a new review for a pull request.
    ///
    /// The default builder produces a `PENDING` (draft) review when sent.
    /// Call [`PullReviewCreateBuilder::event`] to submit immediately.
    #[must_use]
    pub fn create_review(&self, number: u64) -> PullReviewCreateBuilder {
        PullReviewCreateBuilder {
            client: self.client.clone(),
            owner: self.owner.clone(),
            repo: self.repo.clone(),
            number,
            commit_id: None,
            body: None,
            event: None,
            comments: vec![],
        }
    }

    /// Add an inline comment to an existing pending review.
    ///
    /// The GitHub REST API does not support appending comments to an existing
    /// pending review (creating a review is all-or-nothing).
    /// This uses the GraphQL `addPullRequestReviewThread` mutation, which does
    /// support it.
    ///
    /// `review_node_id` is the review's GraphQL `node_id` (NOT its integer
    /// `id`).
    /// When `start_line` is set, the comment is multi-line; the range is
    /// `[start_line, line]` on the chosen `side`.
    ///
    /// Returns the created thread as GitHub resolved it.
    /// Callers should check [`CreatedReviewThread::line`]: the mutation accepts
    /// anchors that are not part of the PR's diff without raising an error, and
    /// the resulting thread (`line: null`) is never rendered in the review UI.
    ///
    /// [`CreatedReviewThread::line`]: models::pulls::CreatedReviewThread::line
    pub async fn add_review_thread(
        &self,
        review_node_id: &str,
        comment: &models::pulls::DraftReviewComment,
    ) -> Result<models::pulls::CreatedReviewThread> {
        let query = indoc::indoc! {"
            mutation AddThread($input: AddPullRequestReviewThreadInput!) {
              addPullRequestReviewThread(input: $input) {
                thread { id line isOutdated }
              }
            }
        "};

        let mut input = serde_json::Map::new();
        input.insert(
            "pullRequestReviewId".to_owned(),
            Value::String(review_node_id.to_owned()),
        );
        input.insert("path".to_owned(), Value::String(comment.path.clone()));
        input.insert("body".to_owned(), Value::String(comment.body.clone()));
        input.insert("line".to_owned(), Value::Number(comment.line.into()));
        if let Some(side) = comment.side {
            input.insert(
                "side".to_owned(),
                Value::String(side_to_str(side).to_owned()),
            );
        }
        if let Some(start_line) = comment.start_line {
            input.insert("startLine".to_owned(), Value::Number(start_line.into()));
            if let Some(start_side) = comment.start_side {
                input.insert(
                    "startSide".to_owned(),
                    Value::String(side_to_str(start_side).to_owned()),
                );
            }
        }

        let body = serde_json::json!({
            "query": query,
            "variables": { "input": Value::Object(input) },
        });

        // `client.graphql` raises any GraphQL `errors` as an `Err`, so a failed
        // mutation surfaces to the caller (and the LLM) rather than reporting
        // success.
        let response: Value = self.client.graphql(&body).await?;

        // A missing or null `thread` alongside an empty `errors` array would
        // otherwise report success for a mutation that created nothing.
        let thread = response
            .pointer("/data/addPullRequestReviewThread/thread")
            .filter(|t| !t.is_null());

        let Some(id) = thread
            .and_then(|t| t.get("id"))
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            return Err(Error::GitHub {
                source: GitHubError {
                    status_code: StatusCode::new(200),
                    message: "addPullRequestReviewThread returned no thread; the comment was not \
                              created"
                        .to_owned(),
                },
                body: Some(response.to_string()),
            });
        };

        Ok(models::pulls::CreatedReviewThread {
            id: id.to_owned(),
            line: thread.and_then(|t| t.get("line")).and_then(Value::as_u64),
            is_outdated: thread
                .and_then(|t| t.get("isOutdated"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    /// Find the GraphQL thread node ID of the thread containing the given REST
    /// comment ID.
    ///
    /// GitHub exposes review-thread anchors only via GraphQL; the REST API
    /// knows about individual comments but not the threads they belong to.
    /// The reply mutation (`addPullRequestReviewThreadReply`) needs the
    /// thread's node ID, not the comment's database ID, so we walk all threads
    /// and match on `fullDatabaseId`.
    ///
    /// Caps at the first 100 threads, each with up to 100 comments.
    /// The same shape as `fetch_review_comments`; pagination can be added later
    /// if PRs in the wild blow past those limits.
    pub async fn fetch_thread_id_for_comment(
        &self,
        pull_number: u64,
        comment_id: u64,
    ) -> Result<String> {
        let query = indoc::indoc! {"
            query Threads($owner: String!, $name: String!, $number: Int!) {
              repository(owner: $owner, name: $name) {
                pullRequest(number: $number) {
                  reviewThreads(first: 100) {
                    nodes {
                      id
                      comments(first: 100) {
                        nodes { fullDatabaseId }
                      }
                    }
                  }
                }
              }
            }
        "};

        let body = serde_json::json!({
            "query": query,
            "variables": {
                "owner": self.owner,
                "name": self.repo,
                "number": pull_number,
            },
        });

        let response: Value = self.client.graphql(&body).await?;
        let threads = response
            .pointer("/data/repository/pullRequest/reviewThreads/nodes")
            .and_then(|v| v.as_array());

        for thread in threads.into_iter().flatten() {
            let thread_id = thread.get("id").and_then(Value::as_str);
            let comments = thread.pointer("/comments/nodes").and_then(|v| v.as_array());
            for comment in comments.into_iter().flatten() {
                let id = parse_full_database_id(comment.get("fullDatabaseId"));
                if id == Some(comment_id)
                    && let Some(tid) = thread_id
                {
                    return Ok(tid.to_owned());
                }
            }
        }

        Err(Error::GitHub {
            source: GitHubError {
                status_code: StatusCode::new(404),
                message: format!(
                    "comment id={comment_id} not found among the review threads of pull \
                     #{pull_number}"
                ),
            },
            body: None,
        })
    }

    /// Append a reply to an existing review thread, attached to the caller's
    /// pending review so the reply stays in `PENDING` state until the review is
    /// submitted from the GitHub UI.
    ///
    /// `thread_node_id` is the thread's GraphQL node ID (as returned by
    /// [`Self::fetch_thread_id_for_comment`]).
    /// `review_node_id` is the node ID of a pending review by the authenticated
    /// user; create one via [`Self::create_review`] if none exists yet.
    pub async fn add_review_thread_reply(
        &self,
        thread_node_id: &str,
        review_node_id: &str,
        body: &str,
    ) -> Result<()> {
        let query = indoc::indoc! {"
            mutation AddReply($input: AddPullRequestReviewThreadReplyInput!) {
              addPullRequestReviewThreadReply(input: $input) {
                comment { id }
              }
            }
        "};

        let mut input = serde_json::Map::new();
        input.insert(
            "pullRequestReviewThreadId".to_owned(),
            Value::String(thread_node_id.to_owned()),
        );
        input.insert(
            "pullRequestReviewId".to_owned(),
            Value::String(review_node_id.to_owned()),
        );
        input.insert("body".to_owned(), Value::String(body.to_owned()));

        let payload = serde_json::json!({
            "query": query,
            "variables": { "input": Value::Object(input) },
        });

        // `client.graphql` raises any GraphQL `errors` as an `Err`, so a failed
        // reply surfaces to the caller (and the LLM) rather than reporting
        // success.
        self.client.graphql::<Value>(&payload).await?;

        Ok(())
    }
}

const fn side_to_str(side: models::pulls::Side) -> &'static str {
    match side {
        models::pulls::Side::Right => "RIGHT",
        models::pulls::Side::Left => "LEFT",
    }
}

/// Return the cursor of the page following a GraphQL `connection`, or `None`
/// when `connection` is the last page.
fn next_cursor(connection: &Value) -> Option<String> {
    let info = connection.get("pageInfo")?;
    if !info.get("hasNextPage")?.as_bool()? {
        return None;
    }

    info.get("endCursor")?.as_str().map(str::to_owned)
}

/// Parse one GraphQL `PullRequestReviewThread` node into a [`ReviewThread`].
///
/// Comments without a parseable `fullDatabaseId` are skipped with a warning,
/// but still counted in [`ReviewThread::comments_count`].
///
/// [`ReviewThread::comments_count`]: models::pulls::ReviewThread::comments_count
/// [`ReviewThread`]: models::pulls::ReviewThread
fn parse_review_thread_node(thread: &Value) -> models::pulls::ReviewThread {
    let flag = |key| thread.get(key).and_then(Value::as_bool).unwrap_or(false);
    let line = |key| thread.get(key).and_then(Value::as_u64);

    let side = parse_diff_side(thread.get("diffSide"));
    let start_side = parse_diff_side(thread.get("startDiffSide"));
    let is_outdated = flag("isOutdated");

    let nodes = thread.pointer("/comments/nodes").and_then(Value::as_array);
    let comments: Vec<_> = nodes
        .into_iter()
        .flatten()
        .filter_map(|c| parse_review_comment_node(c, side, start_side, is_outdated))
        .collect();

    models::pulls::ReviewThread {
        path: thread
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        is_file_level: thread.get("subjectType").and_then(Value::as_str) == Some("FILE"),
        is_resolved: flag("isResolved"),
        is_outdated,
        line: line("line"),
        start_line: line("startLine"),
        original_line: line("originalLine"),
        original_start_line: line("originalStartLine"),
        side,
        start_side,
        diff_hunk: thread
            .pointer("/opener/nodes/0/diffHunk")
            .and_then(Value::as_str)
            .map(str::to_owned),
        comments_count: thread
            .pointer("/comments/totalCount")
            .and_then(Value::as_u64)
            .unwrap_or(comments.len() as u64),
        comments,
    }
}

/// Parse one GraphQL `PullRequestReviewComment` node into a [`ReviewComment`].
///
/// `side` / `start_side` come from the enclosing thread; `thread_outdated` is
/// the thread's `isOutdated` flag, used as a fallback when the per-comment
/// `outdated` field is missing.
///
/// Returns `None` (after a warning) when the node has no parseable
/// `fullDatabaseId`.
///
/// [`ReviewComment`]: models::pulls::ReviewComment
fn parse_review_comment_node(
    comment: &Value,
    side: Option<models::pulls::Side>,
    start_side: Option<models::pulls::Side>,
    thread_outdated: bool,
) -> Option<models::pulls::ReviewComment> {
    let Some(id) = parse_full_database_id(comment.get("fullDatabaseId")) else {
        tracing::warn!(node = %comment, "Skipping review comment with no parseable fullDatabaseId");
        return None;
    };

    let path = comment
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let body = comment
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    // The thread-level `isOutdated` is canonical; the per-comment `outdated`
    // field should agree, but fall back to the thread if it is somehow missing.
    let outdated = comment
        .get("outdated")
        .and_then(Value::as_bool)
        .unwrap_or(thread_outdated);
    let line = comment.get("line").and_then(Value::as_u64);
    let start_line = comment.get("startLine").and_then(Value::as_u64);
    let original_line = comment.get("originalLine").and_then(Value::as_u64);
    let original_start_line = comment.get("originalStartLine").and_then(Value::as_u64);
    let created_at = comment
        .get("createdAt")
        .and_then(Value::as_str)
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&chrono::Utc));
    let user = comment
        .pointer("/author/login")
        .and_then(Value::as_str)
        .map(|login| models::User {
            login: login.to_owned(),
        });
    let in_reply_to_id = parse_full_database_id(comment.pointer("/replyTo/fullDatabaseId"));
    let pull_request_review_id =
        parse_full_database_id(comment.pointer("/pullRequestReview/fullDatabaseId"));

    Some(models::pulls::ReviewComment {
        id,
        pull_request_review_id,
        path,
        line,
        side,
        start_line,
        start_side,
        original_line,
        original_side: side,
        original_start_line,
        original_start_side: start_side,
        in_reply_to_id,
        body,
        user,
        created_at,
        outdated,
        pending: comment.get("state").and_then(Value::as_str) == Some("PENDING"),
    })
}

/// Parse a GraphQL `DiffSide` enum value into [`models::pulls::Side`].
/// Anything other than the two known values yields `None`, which the caller
/// treats as "side unknown" and falls back to defaults at render.
fn parse_diff_side(v: Option<&Value>) -> Option<models::pulls::Side> {
    match v?.as_str()? {
        "RIGHT" => Some(models::pulls::Side::Right),
        "LEFT" => Some(models::pulls::Side::Left),
        _ => None,
    }
}

/// Parse a GraphQL `BigInt` (returned as a JSON string) into a `u64`.
/// Negative or out-of-range values yield `None`.
fn parse_full_database_id(v: Option<&Value>) -> Option<u64> {
    v?.as_str()?.parse().ok()
}

pub struct PullUpdateBuilder {
    pub(crate) client: Octocrab,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) number: u64,
    pub(crate) title: Option<String>,
    pub(crate) body: Option<String>,
}

impl PullUpdateBuilder {
    #[must_use]
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Set the pull request's description.
    #[must_use]
    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = Some(body.into());
        self
    }

    pub async fn send(self) -> Result<models::pulls::PullRequest> {
        #[derive(Serialize)]
        struct UpdatePullBody {
            #[serde(skip_serializing_if = "Option::is_none")]
            title: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            body: Option<String>,
        }

        let payload = UpdatePullBody {
            title: self.title,
            body: self.body,
        };

        self.client
            .patch_json(
                &format!("/repos/{}/{}/pulls/{}", self.owner, self.repo, self.number),
                &payload,
            )
            .await
    }
}

pub struct PullReviewCreateBuilder {
    pub(crate) client: Octocrab,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) number: u64,
    pub(crate) commit_id: Option<String>,
    pub(crate) body: Option<String>,
    pub(crate) event: Option<String>,
    pub(crate) comments: Vec<models::pulls::DraftReviewComment>,
}

impl PullReviewCreateBuilder {
    #[must_use]
    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = Some(body.into());
        self
    }

    #[must_use]
    pub fn commit_id(mut self, commit_id: impl Into<String>) -> Self {
        self.commit_id = Some(commit_id.into());
        self
    }

    /// Set an explicit `event`.
    /// Omit this to leave the review as a draft (GitHub treats a missing event
    /// as `PENDING`).
    #[must_use]
    pub fn event(mut self, event: impl Into<String>) -> Self {
        self.event = Some(event.into());
        self
    }

    #[must_use]
    pub fn comments(mut self, comments: Vec<models::pulls::DraftReviewComment>) -> Self {
        self.comments = comments;
        self
    }

    pub async fn send(self) -> Result<models::pulls::Review> {
        #[derive(Serialize)]
        struct CreateReviewBody {
            #[serde(skip_serializing_if = "Option::is_none")]
            commit_id: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            body: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            event: Option<String>,
            comments: Vec<models::pulls::DraftReviewComment>,
        }

        let payload = CreateReviewBody {
            commit_id: self.commit_id,
            body: self.body,
            event: self.event,
            comments: self.comments,
        };

        self.client
            .post_json(
                &format!(
                    "/repos/{}/{}/pulls/{}/reviews",
                    self.owner, self.repo, self.number
                ),
                &payload,
            )
            .await
    }
}

pub struct PullFilesListBuilder {
    pub(crate) client: Octocrab,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) number: u64,
    pub(crate) page: u64,
    pub(crate) per_page: u8,
}

impl PullFilesListBuilder {
    /// Set the 1-indexed page number to fetch.
    /// Defaults to 1.
    #[must_use]
    pub const fn page(mut self, page: u64) -> Self {
        self.page = page;
        self
    }

    /// Set the number of files per page (max 100 enforced by GitHub).
    /// Defaults to 30.
    #[must_use]
    pub const fn per_page(mut self, per_page: u8) -> Self {
        self.per_page = per_page;
        self
    }

    pub async fn send(self) -> Result<Vec<models::repos::DiffEntry>> {
        let query = vec![
            ("per_page".to_owned(), self.per_page.to_string()),
            ("page".to_owned(), self.page.to_string()),
        ];

        self.client
            .get_json(
                &format!(
                    "/repos/{}/{}/pulls/{}/files",
                    self.owner, self.repo, self.number
                ),
                &query,
            )
            .await
    }
}

pub struct PullCommitsListBuilder {
    pub(crate) client: Octocrab,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) number: u64,
    pub(crate) page: u64,
    pub(crate) per_page: u8,
}

impl PullCommitsListBuilder {
    /// Set the 1-indexed page number to fetch.
    /// Defaults to 1.
    #[must_use]
    pub const fn page(mut self, page: u64) -> Self {
        self.page = page;
        self
    }

    /// Set the number of commits per page (max 100 enforced by GitHub).
    /// Defaults to 30.
    #[must_use]
    pub const fn per_page(mut self, per_page: u8) -> Self {
        self.per_page = per_page;
        self
    }

    pub async fn send(self) -> Result<Vec<models::commits::Commit>> {
        let query = vec![
            ("per_page".to_owned(), self.per_page.to_string()),
            ("page".to_owned(), self.page.to_string()),
        ];

        self.client
            .get_json(
                &format!(
                    "/repos/{}/{}/pulls/{}/commits",
                    self.owner, self.repo, self.number
                ),
                &query,
            )
            .await
    }
}

pub struct PullListBuilder {
    pub(crate) client: Octocrab,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) state: params::State,
    pub(crate) page: u64,
    pub(crate) per_page: u8,
}

impl PullListBuilder {
    #[must_use]
    pub const fn state(mut self, state: params::State) -> Self {
        self.state = state;
        self
    }

    /// Set the 1-indexed page number to fetch.
    /// Defaults to 1.
    #[must_use]
    pub const fn page(mut self, page: u64) -> Self {
        self.page = page;
        self
    }

    #[must_use]
    pub const fn per_page(mut self, per_page: u8) -> Self {
        self.per_page = per_page;
        self
    }

    /// Fetch a single page of pull requests.
    /// See [`IssueListBuilder::send`] for why this does not auto-paginate.
    pub async fn send(self) -> Result<Vec<models::pulls::PullRequest>> {
        let query = vec![
            ("state".to_owned(), self.state.as_str().to_owned()),
            ("per_page".to_owned(), self.per_page.to_string()),
            ("page".to_owned(), self.page.to_string()),
        ];

        self.client
            .get_json(
                &format!("/repos/{}/{}/pulls", self.owner, self.repo),
                &query,
            )
            .await
    }
}

pub struct ReposHandler {
    pub(crate) client: Octocrab,
    pub(crate) owner: String,
    pub(crate) repo: String,
}

impl ReposHandler {
    #[must_use]
    pub fn get_content(&self) -> RepoContentBuilder {
        RepoContentBuilder {
            client: self.client.clone(),
            owner: self.owner.clone(),
            repo: self.repo.clone(),
            path: String::new(),
            reference: None,
        }
    }

    /// Begin building a fetch of a single commit by ref (sha, branch, or tag).
    ///
    /// The response carries commit metadata, aggregate line stats, and a page
    /// of changed files with their patches.
    #[must_use]
    pub fn get_commit(&self, reference: impl Into<String>) -> RepoCommitBuilder {
        RepoCommitBuilder {
            client: self.client.clone(),
            owner: self.owner.clone(),
            repo: self.repo.clone(),
            reference: reference.into(),
            page: 1,
            per_page: 100,
        }
    }

    /// Fetch the first page of the latest check runs on `reference` (a sha,
    /// branch, or tag), up to 100.
    ///
    /// A re-run check replaces its earlier attempts.
    /// Compare [`models::checks::CheckRuns::total_count`] with the runs
    /// returned to tell whether more pages exist.
    // qual:api
    // Called from `.config/jp/tools`, which rustqual doesn't analyse
    // (T-0yh5j3r item 17).
    pub async fn list_check_runs(&self, reference: &str) -> Result<models::checks::CheckRuns> {
        let query = [
            ("filter".to_owned(), "latest".to_owned()),
            ("per_page".to_owned(), "100".to_owned()),
        ];

        self.client
            .get_json(
                &format!(
                    "/repos/{}/{}/commits/{reference}/check-runs",
                    self.owner, self.repo
                ),
                &query,
            )
            .await
    }

    /// Fetch the annotations for check run `id`, up to 100.
    ///
    /// GitHub caps annotations at 50 per GitHub Actions job, so a single page
    /// returns all of them.
    // qual:api
    // Called from `.config/jp/tools`, which rustqual doesn't analyse
    // (T-0yh5j3r item 17).
    pub async fn list_check_run_annotations(
        &self,
        id: u64,
    ) -> Result<Vec<models::checks::Annotation>> {
        let query = [("per_page".to_owned(), "100".to_owned())];

        self.client
            .get_json(
                &format!(
                    "/repos/{}/{}/check-runs/{id}/annotations",
                    self.owner, self.repo
                ),
                &query,
            )
            .await
    }

    /// Fetch the latest status of each context reported on `reference` (a sha,
    /// branch, or tag) through the commit statuses API, up to 100.
    ///
    /// Compare [`models::checks::CombinedStatus::total_count`] with the
    /// statuses returned to tell whether more pages exist.
    // qual:api
    // Called from `.config/jp/tools`, which rustqual doesn't analyse
    // (T-0yh5j3r item 17).
    pub async fn combined_status(&self, reference: &str) -> Result<models::checks::CombinedStatus> {
        let query = [("per_page".to_owned(), "100".to_owned())];

        self.client
            .get_json(
                &format!(
                    "/repos/{}/{}/commits/{reference}/status",
                    self.owner, self.repo
                ),
                &query,
            )
            .await
    }

    /// Download the plain-text log for GitHub Actions job `id`.
    ///
    /// Follows GitHub's redirect to a short-lived signed download URL.
    /// Requires authentication; GitHub returns 403 for anonymous requests, even
    /// on public repositories.
    // qual:api
    // Called from `.config/jp/tools`, which rustqual doesn't analyse
    // (T-0yh5j3r item 17).
    pub async fn job_logs(&self, id: u64) -> Result<String> {
        self.client
            .get_with_accept(
                &format!("/repos/{}/{}/actions/jobs/{id}/logs", self.owner, self.repo),
                "application/vnd.github+json",
            )
            .await
    }

    #[must_use]
    pub fn list_collaborators(&self) -> RepoCollaboratorListBuilder {
        RepoCollaboratorListBuilder {
            client: self.client.clone(),
            owner: self.owner.clone(),
            repo: self.repo.clone(),
            per_page: 100,
        }
    }
}

pub struct RepoContentBuilder {
    pub(crate) client: Octocrab,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) path: String,
    pub(crate) reference: Option<String>,
}

impl RepoContentBuilder {
    #[must_use]
    pub fn path(mut self, path: impl Into<String>) -> Self {
        self.path = path.into();
        self
    }

    #[must_use]
    pub fn r#ref(mut self, reference: impl Into<String>) -> Self {
        self.reference = Some(reference.into());
        self
    }

    pub async fn send(self) -> Result<models::repos::ContentItems> {
        let path = if self.path.is_empty() {
            format!("/repos/{}/{}/contents", self.owner, self.repo)
        } else {
            format!("/repos/{}/{}/contents/{}", self.owner, self.repo, self.path)
        };

        let mut query = vec![];
        if let Some(reference) = self.reference {
            query.push(("ref".to_owned(), reference));
        }

        let value: Value = self.client.get_json(&path, &query).await?;

        let items = match value {
            Value::Array(array) => array,
            value => vec![value],
        }
        .into_iter()
        .map(serde_json::from_value)
        .collect::<std::result::Result<Vec<models::repos::ContentItem>, _>>()?;

        Ok(models::repos::ContentItems::new(items))
    }
}

pub struct RepoCommitBuilder {
    pub(crate) client: Octocrab,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) reference: String,
    pub(crate) page: u64,
    pub(crate) per_page: u8,
}

impl RepoCommitBuilder {
    /// Set the 1-indexed page of changed files to fetch.
    /// Defaults to 1.
    #[must_use]
    pub const fn page(mut self, page: u64) -> Self {
        self.page = page;
        self
    }

    /// Set the number of changed files per page (max 100 enforced by GitHub).
    /// Defaults to 100.
    #[must_use]
    pub const fn per_page(mut self, per_page: u8) -> Self {
        self.per_page = per_page;
        self
    }

    pub async fn send(self) -> Result<models::commits::Commit> {
        let query = vec![
            ("per_page".to_owned(), self.per_page.to_string()),
            ("page".to_owned(), self.page.to_string()),
        ];

        self.client
            .get_json(
                &format!(
                    "/repos/{}/{}/commits/{}",
                    self.owner, self.repo, self.reference
                ),
                &query,
            )
            .await
    }
}

pub struct RepoCollaboratorListBuilder {
    pub(crate) client: Octocrab,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) per_page: u8,
}

impl RepoCollaboratorListBuilder {
    pub async fn send(self) -> Result<Page<models::repos::Collaborator>> {
        let users: Vec<models::User> = self
            .client
            .get_paginated(
                &format!("/repos/{}/{}/collaborators", self.owner, self.repo),
                vec![],
                self.per_page,
            )
            .await?;

        let items = users
            .into_iter()
            .map(|author| models::repos::Collaborator { author })
            .collect();

        Ok(Page::new(items))
    }
}

pub struct SearchHandler {
    pub(crate) client: Octocrab,
}

impl SearchHandler {
    #[must_use]
    pub fn code(&self, query: &str) -> CodeSearchBuilder {
        CodeSearchBuilder {
            client: self.client.clone(),
            query: query.to_owned(),
            per_page: 100,
        }
    }
}

pub struct CodeSearchBuilder {
    pub(crate) client: Octocrab,
    pub(crate) query: String,
    pub(crate) per_page: u8,
}

impl CodeSearchBuilder {
    pub async fn send(self) -> Result<Page<models::search::CodeItem>> {
        let items = self
            .client
            .get_search_paginated(
                "/search/code",
                vec![("q".to_owned(), self.query)],
                self.per_page,
            )
            .await?;

        Ok(Page::new(items))
    }
}
