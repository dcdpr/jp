use chrono::{DateTime, Utc};
use jp_github::models::pulls::{Review, ReviewComment, ReviewState, ReviewThread, Side};

use super::{Repository, auth_optional, handle_404, read_token, review::format_location};
use crate::{Result, to_xml};

/// Review threads per page of tool output.
const THREADS_PER_PAGE: usize = 20;

/// Number of trailing diff hunk lines included for an outdated thread.
///
/// GitHub ends each diff hunk at the commented line, so the trailing lines
/// contain the commented code.
const HUNK_LINES: usize = 8;

/// Error returned when no GitHub token is configured.
///
/// Review threads are fetched via GraphQL, which requires authentication.
const MISSING_TOKEN_ERROR: &str = "Reading pull request reviews requires a GitHub token. Set \
                                   `JP_GITHUB_TOKEN` or `GITHUB_TOKEN`. GitHub rejects \
                                   unauthenticated requests for review threads, even on public \
                                   repositories.";

pub(crate) async fn github_pr_reviews(
    repository: Repository,
    number: u64,
    page: Option<usize>,
) -> Result<String> {
    let Repository { owner, name: repo } = repository;

    if read_token().is_none() {
        return Err(MISSING_TOKEN_ERROR.into());
    }
    auth_optional().await?;

    let client = jp_github::instance();
    let pulls = client.pulls(&owner, &repo);

    // GraphQL reports a missing pull request as a generic error with HTTP 200,
    // so the REST request runs first to return a clear 404 error.
    let reviews = pulls
        .list_reviews(number)
        .await
        .map_err(|e| handle_404(e, format!("Pull #{number} not found in {owner}/{repo}")))?;
    let reviews = client.all_pages(reviews).await?;
    let threads = pulls.fetch_review_threads(number).await?;

    format_reviews(number, reviews, threads, page.unwrap_or(1).max(1))
}

#[derive(serde::Serialize)]
#[serde(rename = "Reviews")]
struct ReviewsXml {
    number: u64,
    threads_count: usize,
    unresolved_threads_count: usize,
    threads_page: usize,
    threads_per_page: usize,
    review: Vec<ReviewXml>,
    thread: Vec<ThreadXml>,
}

#[derive(serde::Serialize)]
struct ReviewXml {
    author: Option<String>,
    state: ReviewState,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
}

#[derive(serde::Serialize)]
struct ThreadXml {
    location: String,
    resolved: bool,
    outdated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    original_code: Option<String>,
    /// Set only when the thread has more comments than were fetched.
    #[serde(skip_serializing_if = "Option::is_none")]
    omitted_comments_count: Option<u64>,
    comment: Vec<CommentXml>,
}

#[derive(serde::Serialize)]
struct CommentXml {
    id: u64,
    author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    created_at: Option<DateTime<Utc>>,
    /// Set to `Some(true)` for comments in an unsubmitted draft review.
    #[serde(skip_serializing_if = "Option::is_none")]
    pending: Option<bool>,
    body: String,
}

/// Format review summaries and one page of `threads` as XML.
///
/// Review summaries appear on page 1 only.
fn format_reviews(
    number: u64,
    reviews: Vec<Review>,
    threads: Vec<ReviewThread>,
    page: usize,
) -> Result<String> {
    let review = if page == 1 {
        reviews.into_iter().filter_map(review_xml).collect()
    } else {
        vec![]
    };

    to_xml(ReviewsXml {
        number,
        threads_count: threads.len(),
        unresolved_threads_count: threads.iter().filter(|t| !t.is_resolved).count(),
        threads_page: page,
        threads_per_page: THREADS_PER_PAGE,
        review,
        thread: threads
            .into_iter()
            .skip((page - 1).saturating_mul(THREADS_PER_PAGE))
            .take(THREADS_PER_PAGE)
            .map(thread_xml)
            .collect(),
    })
}

/// Convert `review` to [`ReviewXml`], returning `None` for an empty `COMMENTED`
/// review.
///
/// GitHub creates an empty `COMMENTED` review for each standalone inline
/// comment or reply, and the comment already appears in its thread.
fn review_xml(review: Review) -> Option<ReviewXml> {
    let body = review.body.filter(|body| !body.trim().is_empty());
    if body.is_none() && review.state == ReviewState::Commented {
        return None;
    }

    Some(ReviewXml {
        author: review.user.map(|user| user.login),
        state: review.state,
        body,
    })
}

fn thread_xml(thread: ReviewThread) -> ThreadXml {
    let fetched = u64::try_from(thread.comments.len()).unwrap_or(u64::MAX);
    let omitted = thread.comments_count.saturating_sub(fetched);

    ThreadXml {
        location: format_thread_location(&thread),
        resolved: thread.is_resolved,
        outdated: thread.is_outdated,
        original_code: thread
            .diff_hunk
            .filter(|_| thread.is_outdated)
            .map(|hunk| last_lines(&hunk, HUNK_LINES)),
        omitted_comments_count: (omitted > 0).then_some(omitted),
        comment: thread.comments.into_iter().map(comment_xml).collect(),
    }
}

fn comment_xml(comment: ReviewComment) -> CommentXml {
    CommentXml {
        id: comment.id,
        author: comment.user.map(|user| user.login),
        created_at: comment.created_at,
        pending: comment.pending.then_some(true),
        body: comment.body,
    }
}

/// Format the thread anchor, such as `src/lib.rs:4-9 (RIGHT)`.
///
/// Falls back to `original_line` when `line` is `None`, and returns the file
/// path alone for file-level threads.
fn format_thread_location(thread: &ReviewThread) -> String {
    let anchor = match thread.line {
        Some(line) => Some((line, thread.start_line)),
        None => thread
            .original_line
            .map(|line| (line, thread.original_start_line)),
    };

    match anchor {
        Some((line, start_line)) if !thread.is_file_level => format_location(
            &thread.path,
            line,
            start_line,
            thread.side.unwrap_or(Side::Right),
            thread.start_side,
        ),
        _ => thread.path.clone(),
    }
}

fn last_lines(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(count)..].join("\n")
}

#[cfg(test)]
#[path = "pr_reviews_tests.rs"]
mod tests;
