use jp_test::mock::{DELETE, GET, MockServer, PATCH, POST};
use serde_json::{Value, json};

use crate::{Error, Octocrab, params};

fn test_client(base_url: &str, token: Option<&str>) -> Octocrab {
    Octocrab::with_base_url(base_url, token)
}

fn issue_json(number: u64) -> Value {
    json!({
        "number": number,
        "title": format!("Issue #{number}"),
        "body": null,
        "html_url": format!("https://github.com/acme/widgets/issues/{number}"),
        "labels": [{"name": "bug", "description": null}],
        "user": {"login": "octocat"},
        "created_at": "2024-01-01T00:00:00Z",
        "closed_at": null,
        "pull_request": null,
        "comments": 0
    })
}

fn issue_comment_json(id: u64, login: &str, body: &str) -> Value {
    json!({
        "id": id,
        "user": { "login": login },
        "body": body,
        "html_url": format!("https://github.com/acme/widgets/issues/42#issuecomment-{id}"),
        "created_at": "2024-02-01T00:00:00Z",
        "updated_at": null
    })
}

fn pull_json(number: u64) -> Value {
    json!({
        "number": number,
        "title": format!("PR #{number}"),
        "body": null,
        "html_url": format!("https://github.com/acme/widgets/pull/{number}"),
        "labels": [{"name": "enhancement", "description": null}],
        "user": {"login": "octocat"},
        "created_at": "2024-01-01T00:00:00Z",
        "closed_at": null,
        "merged_at": null,
        "merge_commit_sha": null,
        "comments": 0,
        "changed_files": 0
    })
}

fn diff_entry_json(filename: &str, patch: Option<&str>) -> Value {
    json!({
        "filename": filename,
        "status": "modified",
        "additions": 3,
        "deletions": 1,
        "changes": 4,
        "previous_filename": null,
        "patch": patch,
    })
}

#[tokio::test]
async fn current_user_sends_auth_header_and_parses_response() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/user")
                .header("authorization", "Bearer test-token");
            then.status(200).json_body(json!({ "login": "alice" }));
        })
        .await;

    let client = test_client(&server.base_url(), Some("test-token"));
    let user = client
        .current()
        .user()
        .await
        .expect("user request to succeed");
    assert_eq!(user.login, "alice");
    mock.assert();
}

#[tokio::test]
async fn current_user_maps_github_error_status_and_message() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(GET).path("/user");
            then.status(404)
                .json_body(json!({ "message": "Not Found" }));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let error = client
        .current()
        .user()
        .await
        .expect_err("request should fail");

    match error {
        Error::GitHub { source, body } => {
            assert_eq!(source.status_code, 404);
            assert_eq!(source.status_code.as_u16(), 404);
            assert_eq!(source.message, "Not Found");
            assert!(
                body.as_deref().is_some_and(|b| b.contains("Not Found")),
                "expected serialized github error body"
            );
        }
        other => panic!("unexpected error variant: {other:?}"),
    }

    mock.assert();
}

#[tokio::test]
async fn issues_list_returns_requested_page_only() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/repos/acme/widgets/issues")
                .query_param("state", "open")
                .query_param("per_page", "2")
                .query_param("page", "3");
            then.status(200).json_body(json!([issue_json(5)]));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let issues = client
        .issues("acme", "widgets")
        .list()
        .page(3)
        .per_page(2)
        .send()
        .await
        .expect("list issues");

    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].number, 5);
    mock.assert();
}

#[tokio::test]
async fn issues_list_forwards_explicit_state_filter() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/repos/acme/widgets/issues")
                .query_param("state", "closed")
                .query_param("per_page", "100")
                .query_param("page", "1");
            then.status(200).json_body(json!([issue_json(9)]));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let issues = client
        .issues("acme", "widgets")
        .list()
        .state(params::State::Closed)
        .per_page(100)
        .send()
        .await
        .expect("list issues");

    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].number, 9);
    mock.assert();
}

#[tokio::test]
async fn issue_list_comments_returns_requested_page() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/repos/acme/widgets/issues/42/comments")
                .query_param("per_page", "10")
                .query_param("page", "2");
            then.status(200).json_body(json!([
                issue_comment_json(101, "alice", "first"),
                issue_comment_json(102, "bob", "second")
            ]));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let comments = client
        .issues("acme", "widgets")
        .list_comments(42)
        .page(2)
        .per_page(10)
        .send()
        .await
        .expect("list comments");

    assert_eq!(comments.len(), 2);
    assert_eq!(comments[0].id, 101);
    assert_eq!(comments[0].user.login, "alice");
    assert_eq!(comments[0].body.as_deref(), Some("first"));
    assert_eq!(comments[1].id, 102);
    mock.assert();
}

#[tokio::test]
async fn issue_create_serializes_expected_payload() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/repos/acme/widgets/issues")
                .json_body(json!({
                    "title": "Add tests",
                    "body": "Need coverage",
                    "labels": ["bug", "good first issue"],
                    "assignees": ["alice"]
                }));
            then.status(201).json_body(issue_json(42));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let issue = client
        .issues("acme", "widgets")
        .create("Add tests")
        .body("Need coverage")
        .labels(Some(vec!["bug".to_owned(), "good first issue".to_owned()]))
        .assignees(Some(vec!["alice".to_owned()]))
        .send()
        .await
        .expect("create issue");

    assert_eq!(issue.number, 42);
    mock.assert();
}

fn pending_review_json(id: u64, login: &str) -> Value {
    json!({
        "id": id,
        "node_id": format!("nid_{id}"),
        "user": {"login": login},
        "body": null,
        "state": "PENDING",
        "html_url": format!("https://github.com/acme/widgets/pull/7#pullrequestreview-{id}"),
        "submitted_at": null,
        "commit_id": "deadbeef"
    })
}

#[tokio::test]
async fn pulls_add_review_thread_posts_graphql_mutation() {
    use crate::models::pulls::{DraftReviewComment, Side};

    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/graphql")
                .body_includes("addPullRequestReviewThread")
                .body_includes("\"pullRequestReviewId\":\"R_kgDOABCDEFG\"")
                .body_includes("\"path\":\"src/lib.rs\"")
                .body_includes("\"line\":12")
                .body_includes("\"side\":\"RIGHT\"");
            then.status(200).json_body(json!({
                "data": {
                    "addPullRequestReviewThread": {
                        "thread": { "id": "PRRT_abc123", "line": 12, "isOutdated": false }
                    }
                }
            }));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let thread = client
        .pulls("acme", "widgets")
        .add_review_thread("R_kgDOABCDEFG", &DraftReviewComment {
            path: "src/lib.rs".to_owned(),
            body: "this needs fixing".to_owned(),
            line: 12,
            side: Some(Side::Right),
            start_line: None,
            start_side: None,
        })
        .await
        .expect("add review thread");

    assert_eq!(thread.id, "PRRT_abc123");
    assert_eq!(thread.line, Some(12));
    assert!(!thread.is_outdated);
    mock.assert();
}

#[tokio::test]
async fn pulls_add_review_thread_reports_unanchored_thread() {
    use crate::models::pulls::DraftReviewComment;

    // GitHub accepts anchors outside the PR's diff without a GraphQL error;
    // the created thread comes back with `line: null` and is never rendered
    // in the review UI. The caller must be able to see that, so `line` maps
    // to `None` instead of being swallowed.
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST).path("/graphql");
            then.status(200).json_body(json!({
                "data": {
                    "addPullRequestReviewThread": {
                        "thread": { "id": "PRRT_ghost", "line": null, "isOutdated": false }
                    }
                }
            }));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let thread = client
        .pulls("acme", "widgets")
        .add_review_thread("R_kgDOABCDEFG", &DraftReviewComment {
            path: "src/lib.rs".to_owned(),
            body: "x".to_owned(),
            line: 751,
            side: None,
            start_line: None,
            start_side: None,
        })
        .await
        .expect("mutation succeeded");

    assert_eq!(thread.id, "PRRT_ghost");
    assert_eq!(thread.line, None);
    mock.assert();
}

#[tokio::test]
async fn pulls_add_review_thread_errors_on_missing_thread() {
    use crate::{Error, models::pulls::DraftReviewComment};

    // A null `thread` without an accompanying `errors` array must not be
    // reported as success: nothing was created.
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST).path("/graphql");
            then.status(200).json_body(json!({
                "data": { "addPullRequestReviewThread": { "thread": null } }
            }));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let err = client
        .pulls("acme", "widgets")
        .add_review_thread("R_kgDOABCDEFG", &DraftReviewComment {
            path: "src/lib.rs".to_owned(),
            body: "x".to_owned(),
            line: 1,
            side: None,
            start_line: None,
            start_side: None,
        })
        .await
        .expect_err("null thread must not be reported as success");

    match err {
        Error::GitHub { source, .. } => {
            assert!(
                source.message.contains("returned no thread"),
                "unexpected error message: {}",
                source.message
            );
        }
        other => panic!("unexpected error variant: {other:?}"),
    }
    mock.assert();
}

#[tokio::test]
async fn pulls_add_review_thread_surfaces_graphql_errors() {
    use crate::{Error, models::pulls::DraftReviewComment};

    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST).path("/graphql");
            then.status(200).json_body(json!({
                "data": null,
                "errors": [{"message": "Pull request review not found"}]
            }));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let err = client
        .pulls("acme", "widgets")
        .add_review_thread("missing", &DraftReviewComment {
            path: "src/lib.rs".to_owned(),
            body: "x".to_owned(),
            line: 1,
            side: None,
            start_line: None,
            start_side: None,
        })
        .await
        .expect_err("GraphQL errors should surface");

    match err {
        Error::GitHub { source, .. } => {
            assert!(
                source.message.contains("Pull request review not found"),
                "unexpected error message: {}",
                source.message
            );
        }
        other => panic!("unexpected error variant: {other:?}"),
    }
    mock.assert();
}

#[tokio::test]
async fn pulls_create_review_serializes_pending_payload() {
    use crate::models::pulls::{DraftReviewComment, ReviewState, Side};

    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/repos/acme/widgets/pulls/7/reviews")
                .json_body(json!({
                    "body": "Drafted by jp",
                    "comments": [
                        {
                            "path": "src/lib.rs",
                            "body": "single line",
                            "line": 12,
                            "side": "RIGHT"
                        },
                        {
                            "path": "src/main.rs",
                            "body": "ranged",
                            "line": 30,
                            "side": "RIGHT",
                            "start_line": 25,
                            "start_side": "RIGHT"
                        }
                    ]
                }));
            then.status(200).json_body(pending_review_json(99, "alice"));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let review = client
        .pulls("acme", "widgets")
        .create_review(7)
        .body("Drafted by jp")
        .comments(vec![
            DraftReviewComment {
                path: "src/lib.rs".to_owned(),
                body: "single line".to_owned(),
                line: 12,
                side: Some(Side::Right),
                start_line: None,
                start_side: None,
            },
            DraftReviewComment {
                path: "src/main.rs".to_owned(),
                body: "ranged".to_owned(),
                line: 30,
                side: Some(Side::Right),
                start_line: Some(25),
                start_side: Some(Side::Right),
            },
        ])
        .send()
        .await
        .expect("create review");

    assert_eq!(review.id, 99);
    assert_eq!(review.state, ReviewState::Pending);
    mock.assert();
}

#[tokio::test]
async fn pulls_list_reviews_returns_pending_for_user() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/repos/acme/widgets/pulls/7/reviews")
                .query_param("per_page", "100")
                .query_param("page", "1");
            then.status(200)
                .json_body(json!([pending_review_json(11, "alice")]));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let page = client
        .pulls("acme", "widgets")
        .list_reviews(7)
        .await
        .expect("list reviews");
    let reviews = client.all_pages(page).await.expect("all pages");

    assert_eq!(reviews.len(), 1);
    assert_eq!(reviews[0].id, 11);
    assert_eq!(
        reviews[0].user.as_ref().map(|u| u.login.as_str()),
        Some("alice")
    );
    mock.assert();
}

#[tokio::test]
#[allow(clippy::too_many_lines, reason = "large mock fixture")]
async fn pulls_fetch_review_comments_inherits_thread_side_and_outdated() {
    use crate::models::pulls::Side;

    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST).path("/graphql");
            then.status(200).json_body(json!({
                "data": {
                    "repository": {
                        "pullRequest": {
                            "reviewThreads": {
                                "nodes": [
                                    // Live thread on the new file (RIGHT)
                                    // — `line` is set even though this is a
                                    // pending review comment.
                                    {
                                        "isOutdated": false,
                                        "diffSide": "RIGHT",
                                        "startDiffSide": null,
                                        "comments": {
                                            "nodes": [
                                                {
                                                    "fullDatabaseId": "100",
                                                    "path": "src/lib.rs",
                                                    "outdated": false,
                                                    "line": 12,
                                                    "startLine": null,
                                                    "originalLine": 12,
                                                    "originalStartLine": null,
                                                    "body": "still here",
                                                    "createdAt": "2024-01-01T00:00:00Z",
                                                    "author": { "login": "alice" },
                                                    "replyTo": null,
                                                    "pullRequestReview": { "fullDatabaseId": "7" }
                                                }
                                            ]
                                        }
                                    },
                                    // Outdated thread on the old file (LEFT),
                                    // multi-line. `line` is null — caller
                                    // can fall back to `original_line`.
                                    {
                                        "isOutdated": true,
                                        "diffSide": "LEFT",
                                        "startDiffSide": "LEFT",
                                        "comments": {
                                            "nodes": [
                                                {
                                                    "fullDatabaseId": "200",
                                                    "path": "src/main.rs",
                                                    "outdated": true,
                                                    "line": null,
                                                    "startLine": null,
                                                    "originalLine": 30,
                                                    "originalStartLine": 25,
                                                    "body": "force-pushed",
                                                    "createdAt": "2024-01-02T00:00:00Z",
                                                    "author": { "login": "alice" },
                                                    "replyTo": null,
                                                    "pullRequestReview": { "fullDatabaseId": "7" }
                                                },
                                                {
                                                    "fullDatabaseId": "201",
                                                    "path": "src/main.rs",
                                                    "outdated": true,
                                                    "line": null,
                                                    "startLine": null,
                                                    "originalLine": 30,
                                                    "originalStartLine": 25,
                                                    "body": "reply on outdated",
                                                    "createdAt": "2024-01-03T00:00:00Z",
                                                    "author": { "login": "bob" },
                                                    "replyTo": { "fullDatabaseId": "200" },
                                                    "pullRequestReview": { "fullDatabaseId": "7" }
                                                }
                                            ]
                                        }
                                    }
                                ]
                            }
                        }
                    }
                }
            }));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let comments = client
        .pulls("acme", "widgets")
        .fetch_review_comments(7)
        .await
        .expect("fetch review comments");

    assert_eq!(comments.len(), 3);

    let live = comments.iter().find(|c| c.id == 100).expect("live comment");
    assert!(!live.outdated);
    assert_eq!(live.line, Some(12));
    assert_eq!(live.side, Some(Side::Right));
    assert_eq!(live.path, "src/lib.rs");
    assert_eq!(live.user.as_ref().map(|u| u.login.as_str()), Some("alice"));

    let outdated_parent = comments.iter().find(|c| c.id == 200).expect("outdated");
    assert!(outdated_parent.outdated);
    assert_eq!(outdated_parent.line, None);
    assert_eq!(outdated_parent.original_line, Some(30));
    assert_eq!(outdated_parent.original_start_line, Some(25));
    assert_eq!(outdated_parent.side, Some(Side::Left));
    assert_eq!(outdated_parent.start_side, Some(Side::Left));

    let reply = comments.iter().find(|c| c.id == 201).expect("reply");
    assert!(reply.outdated, "reply inherits the thread's outdated flag");
    assert_eq!(reply.in_reply_to_id, Some(200));
    assert_eq!(reply.side, Some(Side::Left));

    mock.assert();
}

fn review_thread_json(path: &str, comment_id: u64) -> Value {
    json!({
        "path": path,
        "subjectType": "LINE",
        "isResolved": false,
        "isOutdated": false,
        "line": 12,
        "startLine": null,
        "originalLine": 12,
        "originalStartLine": null,
        "diffSide": "RIGHT",
        "startDiffSide": null,
        "opener": { "nodes": [{ "diffHunk": "@@ -10,2 +10,3 @@\n a\n+b" }] },
        "comments": {
            "totalCount": 1,
            "nodes": [{
                "fullDatabaseId": comment_id.to_string(),
                "path": path,
                "state": "SUBMITTED",
                "outdated": false,
                "line": 12,
                "startLine": null,
                "originalLine": 12,
                "originalStartLine": null,
                "body": "Why?",
                "createdAt": "2024-01-01T00:00:00Z",
                "author": { "login": "alice" },
                "replyTo": null,
                "pullRequestReview": { "fullDatabaseId": "7" }
            }]
        }
    })
}

fn review_threads_page_json(threads: &[Value], next_cursor: Option<&str>) -> Value {
    json!({
        "data": { "repository": { "pullRequest": { "reviewThreads": {
            "pageInfo": {
                "hasNextPage": next_cursor.is_some(),
                "endCursor": next_cursor.unwrap_or("last")
            },
            "nodes": threads
        }}}}
    })
}

#[tokio::test]
async fn pulls_fetch_review_comments_reads_every_page_of_threads() {
    let server = MockServer::start_async().await;
    let first = server
        .mock_async(|when, then| {
            when.method(POST).path("/graphql").body_excludes("cursor-1");
            then.status(200).json_body(review_threads_page_json(
                &[review_thread_json("src/a.rs", 100)],
                Some("cursor-1"),
            ));
        })
        .await;
    let second = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/graphql")
                .body_includes("\"after\":\"cursor-1\"");
            then.status(200).json_body(review_threads_page_json(
                &[review_thread_json("src/b.rs", 200)],
                None,
            ));
        })
        .await;

    let comments = test_client(&server.base_url(), None)
        .pulls("acme", "widgets")
        .fetch_review_comments(7)
        .await
        .expect("fetch review comments");

    let ids: Vec<_> = comments.iter().map(|c| c.id).collect();
    assert_eq!(ids, vec![100, 200]);
    first.assert();
    second.assert();
}

#[tokio::test]
async fn pulls_fetch_review_threads_parses_thread_state_and_anchor() {
    use crate::models::pulls::Side;

    let mut file_thread = review_thread_json("src/b.rs", 200);
    file_thread["subjectType"] = json!("FILE");
    file_thread["comments"]["nodes"][0]["state"] = json!("PENDING");

    let mut thread = review_thread_json("src/a.rs", 100);
    thread["isResolved"] = json!(true);
    thread["isOutdated"] = json!(true);
    thread["line"] = json!(null);
    thread["originalLine"] = json!(30);
    thread["originalStartLine"] = json!(25);
    thread["diffSide"] = json!("LEFT");
    thread["startDiffSide"] = json!("LEFT");
    thread["comments"]["totalCount"] = json!(140);

    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/graphql")
                .body_includes("isResolved")
                .body_includes("diffHunk");
            then.status(200)
                .json_body(review_threads_page_json(&[thread, file_thread], None));
        })
        .await;

    let threads = test_client(&server.base_url(), None)
        .pulls("acme", "widgets")
        .fetch_review_threads(7)
        .await
        .expect("fetch review threads");

    assert_eq!(threads.len(), 2);
    assert!(threads[1].is_file_level);
    assert!(threads[1].comments[0].pending);

    let thread = &threads[0];
    assert_eq!(thread.path, "src/a.rs");
    assert!(!thread.is_file_level);
    assert!(thread.is_resolved);
    assert!(thread.is_outdated);
    assert_eq!(thread.line, None);
    assert_eq!(thread.start_line, None);
    assert_eq!(thread.original_line, Some(30));
    assert_eq!(thread.original_start_line, Some(25));
    assert_eq!(thread.side, Some(Side::Left));
    assert_eq!(thread.start_side, Some(Side::Left));
    assert_eq!(
        thread.diff_hunk.as_deref(),
        Some("@@ -10,2 +10,3 @@\n a\n+b")
    );
    assert_eq!(thread.comments_count, 140);
    assert_eq!(thread.comments.len(), 1);
    assert_eq!(thread.comments[0].id, 100);
    assert!(!thread.comments[0].pending);
    mock.assert();
}

#[tokio::test]
async fn pulls_delete_review_treats_204_as_success() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(DELETE)
                .path("/repos/acme/widgets/pulls/7/reviews/11");
            then.status(204);
        })
        .await;

    let client = test_client(&server.base_url(), None);
    client
        .pulls("acme", "widgets")
        .delete_review(7, 11)
        .await
        .expect("delete pending review");
    mock.assert();
}

#[tokio::test]
async fn pulls_list_files_returns_requested_page_only() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/repos/acme/widgets/pulls/42/files")
                .query_param("per_page", "100")
                .query_param("page", "2");
            then.status(200).json_body(json!([
                diff_entry_json("src/foo.rs", Some("@@ -1 +1 @@\n-a\n+b")),
                diff_entry_json("src/bar.rs", None),
            ]));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let entries = client
        .pulls("acme", "widgets")
        .list_files(42)
        .page(2)
        .per_page(100)
        .send()
        .await
        .expect("list files");

    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].filename, "src/foo.rs");
    assert_eq!(entries[0].patch.as_deref(), Some("@@ -1 +1 @@\n-a\n+b"));
    assert_eq!(entries[1].filename, "src/bar.rs");
    assert!(entries[1].patch.is_none());
    mock.assert();
}

fn pr_commit_json(sha: &str, message: &str, login: Option<&str>) -> Value {
    let author = match login {
        Some(login) => json!({ "login": login }),
        None => Value::Null,
    };

    json!({
        "sha": sha,
        "commit": {
            "message": message,
            "author": {
                "name": "Mona",
                "email": "mona@example.com",
                "date": "2024-03-01T00:00:00Z"
            }
        },
        "author": author,
    })
}

#[tokio::test]
async fn pulls_list_commits_returns_requested_page_only() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/repos/acme/widgets/pulls/42/commits")
                .query_param("per_page", "100")
                .query_param("page", "2");
            then.status(200).json_body(json!([
                pr_commit_json("abc123", "fix: thing\n\nbody", Some("octocat")),
                pr_commit_json("def456", "chore: other", None),
            ]));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let commits = client
        .pulls("acme", "widgets")
        .list_commits(42)
        .page(2)
        .per_page(100)
        .send()
        .await
        .expect("list commits");

    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].sha, "abc123");
    assert_eq!(commits[0].commit.message, "fix: thing\n\nbody");
    assert_eq!(
        commits[0].author.as_ref().map(|u| u.login.as_str()),
        Some("octocat")
    );
    assert_eq!(
        commits[0]
            .commit
            .author
            .as_ref()
            .and_then(|a| a.name.as_deref()),
        Some("Mona")
    );
    // The list endpoint omits per-commit files and stats.
    assert!(commits[0].files.is_none());
    assert!(commits[0].stats.is_none());
    assert!(commits[1].author.is_none());
    mock.assert();
}

#[tokio::test]
async fn repo_get_commit_parses_metadata_files_and_stats() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/repos/acme/widgets/commits/abc123")
                .query_param("per_page", "100")
                .query_param("page", "1");
            then.status(200).json_body(json!({
                "sha": "abc123",
                "commit": {
                    "message": "fix: thing",
                    "author": {
                        "name": "Mona",
                        "email": "mona@example.com",
                        "date": "2024-03-01T00:00:00Z"
                    }
                },
                "author": { "login": "octocat" },
                "stats": { "additions": 10, "deletions": 2, "total": 12 },
                "files": [
                    diff_entry_json("src/foo.rs", Some("@@ -1 +1 @@\n-a\n+b")),
                ]
            }));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let commit = client
        .repos("acme", "widgets")
        .get_commit("abc123")
        .send()
        .await
        .expect("get commit");

    assert_eq!(commit.sha, "abc123");
    assert_eq!(commit.commit.message, "fix: thing");
    let stats = commit.stats.expect("stats present");
    assert_eq!(stats.additions, 10);
    assert_eq!(stats.deletions, 2);
    assert_eq!(stats.total, 12);
    let files = commit.files.expect("files present");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].filename, "src/foo.rs");
    assert_eq!(files[0].patch.as_deref(), Some("@@ -1 +1 @@\n-a\n+b"));
    mock.assert();
}

#[tokio::test]
async fn pulls_get_exposes_changed_files_count() {
    let server = MockServer::start_async().await;
    let mut pr = pull_json(42);
    pr["changed_files"] = json!(17);
    pr["comments"] = json!(3);

    let mock = server
        .mock_async(|when, then| {
            when.method(GET).path("/repos/acme/widgets/pulls/42");
            then.status(200).json_body(pr);
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let pull = client
        .pulls("acme", "widgets")
        .get(42)
        .await
        .expect("get pull");

    assert_eq!(pull.changed_files, 17);
    assert_eq!(pull.comments, 3);
    mock.assert();
}

#[tokio::test]
async fn pulls_update_sends_title_and_body() {
    let server = MockServer::start_async().await;
    let mut pr = pull_json(42);
    pr["title"] = json!("feat: New title");
    pr["body"] = json!("New description.");

    let mock = server
        .mock_async(|when, then| {
            when.method(PATCH)
                .path("/repos/acme/widgets/pulls/42")
                .json_body(json!({
                    "title": "feat: New title",
                    "body": "New description."
                }));
            then.status(200).json_body(pr);
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let pull = client
        .pulls("acme", "widgets")
        .update(42)
        .title("feat: New title")
        .body("New description.")
        .send()
        .await
        .expect("update pull");

    assert_eq!(pull.title.as_deref(), Some("feat: New title"));
    assert_eq!(pull.body.as_deref(), Some("New description."));
    mock.assert();
}

#[tokio::test]
async fn pulls_update_omits_unset_fields() {
    // GitHub leaves an omitted field unchanged, so a title-only edit must not
    // send `body` in any form.
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(PATCH)
                .path("/repos/acme/widgets/pulls/42")
                .json_body(json!({ "title": "fix: Only the title" }));
            then.status(200).json_body(pull_json(42));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    client
        .pulls("acme", "widgets")
        .update(42)
        .title("fix: Only the title")
        .send()
        .await
        .expect("update pull");

    mock.assert();
}

#[tokio::test]
async fn pulls_list_uses_state_query() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/repos/acme/widgets/pulls")
                .query_param("state", "closed")
                .query_param("per_page", "100")
                .query_param("page", "2");
            then.status(200).json_body(json!([pull_json(12)]));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let pulls = client
        .pulls("acme", "widgets")
        .list()
        .state(params::State::Closed)
        .page(2)
        .per_page(100)
        .send()
        .await
        .expect("list pulls");

    assert_eq!(pulls.len(), 1);
    assert_eq!(pulls[0].number, 12);
    mock.assert();
}

#[tokio::test]
async fn repo_content_request_supports_ref_and_single_object_response() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/repos/acme/widgets/contents/README.md")
                .query_param("ref", "main");
            then.status(200).json_body(json!({
                "path": "README.md",
                "type": "file",
                "content": "aGVsbG8=",
                "encoding": "base64"
            }));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let items = client
        .repos("acme", "widgets")
        .get_content()
        .path("README.md")
        .r#ref("main")
        .send()
        .await
        .expect("get content")
        .take_items();

    assert_eq!(items.len(), 1);
    assert_eq!(items[0].path, "README.md");
    assert_eq!(items[0].r#type, "file");
    mock.assert();
}

#[tokio::test]
async fn collaborators_map_to_expected_shape() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/repos/acme/widgets/collaborators")
                .query_param("per_page", "100")
                .query_param("page", "1");
            then.status(200).json_body(json!([{ "login": "alice" }]));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let page = client
        .repos("acme", "widgets")
        .list_collaborators()
        .send()
        .await
        .expect("list collaborators");
    let collaborators = client.all_pages(page).await.expect("all pages");

    assert_eq!(collaborators.len(), 1);
    assert_eq!(collaborators[0].author.login, "alice");
    mock.assert();
}

#[tokio::test]
async fn code_search_uses_items_payload_shape() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/search/code")
                .query_param("q", "foo repo:acme/widgets")
                .query_param("per_page", "100")
                .query_param("page", "1");
            then.status(200).json_body(json!({
                "items": [
                    {"path": "src/lib.rs", "sha": "abc123"}
                ]
            }));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let page = client
        .search()
        .code("foo repo:acme/widgets")
        .send()
        .await
        .expect("search code");
    let items = client.all_pages(page).await.expect("all pages");

    assert_eq!(items.len(), 1);
    assert_eq!(items[0].path, "src/lib.rs");
    assert_eq!(items[0].sha, "abc123");
    mock.assert();
}

#[tokio::test]
async fn graphql_posts_json_to_graphql_endpoint() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST)
                .path("/graphql")
                .json_body(json!({"query": "{ viewer { login } }"}));
            then.status(200).json_body(json!({
                "data": {
                    "viewer": {
                        "login": "alice"
                    }
                }
            }));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let result: Value = client
        .graphql(&json!({"query": "{ viewer { login } }"}))
        .await
        .expect("graphql request");

    assert_eq!(result["data"]["viewer"]["login"], "alice");
    mock.assert();
}

#[tokio::test]
async fn graphql_surfaces_top_level_errors_as_error() {
    use crate::Error;

    // GitHub answers GraphQL failures with HTTP 200 plus a top-level `errors`
    // array. `graphql` must turn that into an `Err` so it reaches the caller
    // (and, for tool-backed calls, the LLM) rather than being read as success.
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST).path("/graphql");
            then.status(200).json_body(json!({
                "data": null,
                "errors": [{"message": "Field 'bogus' doesn't exist on type 'Query'"}]
            }));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let err = client
        .graphql::<Value>(&json!({"query": "{ bogus }"}))
        .await
        .expect_err("top-level GraphQL errors should surface as Err");

    match err {
        Error::GitHub { source, .. } => assert!(
            source.message.contains("Field 'bogus' doesn't exist"),
            "unexpected error message: {}",
            source.message
        ),
        other => panic!("unexpected error variant: {other:?}"),
    }
    mock.assert();
}

#[tokio::test]
async fn repo_list_check_runs_asks_for_the_latest_attempts() {
    use crate::models::checks::{CheckConclusion, CheckStatus};

    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/repos/acme/widgets/commits/abc123/check-runs")
                .query_param("filter", "latest")
                .query_param("per_page", "100");
            then.status(200).json_body(json!({
                "total_count": 2,
                "check_runs": [
                    {
                        "id": 7,
                        "name": "docs",
                        "status": "completed",
                        "conclusion": "failure",
                        "started_at": "2024-03-01T00:00:00Z",
                        "completed_at": "2024-03-01T00:05:00Z",
                        "html_url": "https://github.com/acme/widgets/actions/runs/1/job/7",
                        "output": { "title": null, "summary": null, "annotations_count": 3 },
                        "app": { "slug": "github-actions" }
                    },
                    {
                        "id": 8,
                        "name": "external",
                        "status": "some_new_status",
                        "conclusion": null,
                        "started_at": null,
                        "completed_at": null,
                        "html_url": null,
                        "output": { "title": null, "summary": null },
                        "app": { "slug": "some-app" }
                    }
                ]
            }));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let runs = client
        .repos("acme", "widgets")
        .list_check_runs("abc123")
        .await
        .expect("list check runs");

    assert_eq!(runs.total_count, 2);
    let [docs, external] = runs.check_runs.as_slice() else {
        panic!("expected two check runs, got {:?}", runs.check_runs);
    };
    assert_eq!(docs.status, CheckStatus::Completed);
    assert_eq!(docs.conclusion, Some(CheckConclusion::Failure));
    assert_eq!(docs.output.annotations_count, 3);
    assert!(docs.is_actions_job());
    assert_eq!(external.status, CheckStatus::Unknown);
    assert_eq!(external.output.annotations_count, 0);
    assert!(!external.is_actions_job());
    mock.assert();
}

#[tokio::test]
async fn repo_list_check_run_annotations_parses_levels() {
    use crate::models::checks::AnnotationLevel;

    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/repos/acme/widgets/check-runs/7/annotations")
                .query_param("per_page", "100");
            then.status(200).json_body(json!([{
                "path": "src/lib.rs",
                "start_line": 13,
                "end_line": 13,
                "annotation_level": "failure",
                "title": null,
                "message": "unresolved link to `layout::site`"
            }, {
                "path": "src/lib.rs",
                "start_line": 20,
                "end_line": 20,
                "annotation_level": null,
                "title": null,
                "message": null
            }]));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let annotations = client
        .repos("acme", "widgets")
        .list_check_run_annotations(7)
        .await
        .expect("list annotations");

    assert_eq!(annotations.len(), 2);
    assert_eq!(annotations[0].path, "src/lib.rs");
    assert_eq!(annotations[0].start_line, 13);
    assert_eq!(
        annotations[0].annotation_level,
        Some(AnnotationLevel::Failure)
    );
    assert_eq!(
        annotations[0].message.as_deref(),
        Some("unresolved link to `layout::site`")
    );
    // GitHub's schema lets both be null; such an annotation must not fail the
    // whole response.
    assert_eq!(annotations[1].annotation_level, None);
    assert_eq!(annotations[1].message, None);
    mock.assert();
}

#[tokio::test]
async fn repo_combined_status_parses_each_context() {
    use crate::models::checks::StatusState;

    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/repos/acme/widgets/commits/abc123/status")
                .query_param("per_page", "100");
            then.status(200).json_body(json!({
                "state": "pending",
                "total_count": 2,
                "statuses": [
                    {
                        "context": "merge-when-green",
                        "state": "pending",
                        "description": "Waiting for label: merge-when-green",
                        "target_url": "https://github.com/acme/widgets/actions/runs/1"
                    },
                    {
                        "context": "external",
                        "state": "some_new_state",
                        "description": null,
                        "target_url": null
                    }
                ]
            }));
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let status = client
        .repos("acme", "widgets")
        .combined_status("abc123")
        .await
        .expect("combined status");

    assert_eq!(status.total_count, 2);
    let [gate, external] = status.statuses.as_slice() else {
        panic!("expected two statuses, got {:?}", status.statuses);
    };
    assert_eq!(gate.context, "merge-when-green");
    assert_eq!(gate.state, StatusState::Pending);
    assert_eq!(
        gate.description.as_deref(),
        Some("Waiting for label: merge-when-green")
    );
    assert_eq!(external.state, StatusState::Unknown);
    assert_eq!(external.target_url, None);
    mock.assert();
}

/// GitHub answers the job-log endpoint with a redirect to the log itself.
#[tokio::test]
async fn repo_job_logs_follows_the_redirect_to_the_log() {
    let server = MockServer::start_async().await;
    let redirect = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/repos/acme/widgets/actions/jobs/7/logs");
            then.status(302)
                .header("location", server.url("/blobs/job-7.txt"));
        })
        .await;
    let log = server
        .mock_async(|when, then| {
            when.method(GET).path("/blobs/job-7.txt");
            then.status(200)
                .body("2024-03-01T00:00:00.0000000Z error: boom\n");
        })
        .await;

    let client = test_client(&server.base_url(), None);
    let text = client
        .repos("acme", "widgets")
        .job_logs(7)
        .await
        .expect("download job log");

    assert_eq!(text, "2024-03-01T00:00:00.0000000Z error: boom\n");
    redirect.assert();
    log.assert();
}
