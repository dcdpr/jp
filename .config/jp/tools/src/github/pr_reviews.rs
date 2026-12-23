use std::collections::HashSet;

use chrono::{DateTime, Utc};
use jp_github::models::pulls::{Review, ReviewComment, ReviewState, ReviewThread, Side};

use super::{auth, handle_404, parse_repo, review::format_location};
use crate::{Result, to_xml};

/// Review threads per page of tool output.
const THREADS_PER_PAGE: usize = 20;

/// Number of trailing diff hunk lines shown for an outdated thread.
///
/// GitHub ends a comment's hunk at the commented line, so the tail holds the
/// code the thread is about.
const HUNK_LINES: usize = 8;

pub(crate) async fn github_pr_reviews(
    repository: Option<String>,
    number: u64,
    page: Option<usize>,
) -> Result<String> {
    let (owner, repo) = parse_repo(repository)?;

    // Review threads are only available through GraphQL, which refuses
    // anonymous requests.
    auth().await?;

    let client = jp_github::instance();
    let pulls = client.pulls(&owner, &repo);

    // GraphQL reports a missing pull request as a generic error with status
    // 200, so the REST request goes first to produce a clear message.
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
    /// Set when the thread has more comments than were fetched.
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
    /// Set on a comment in a review its author has not submitted.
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
    let pending: HashSet<u64> = reviews
        .iter()
        .filter(|review| review.state == ReviewState::Pending)
        .map(|review| review.id)
        .collect();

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
            .map(|thread| thread_xml(thread, &pending))
            .collect(),
    })
}

/// Convert `review`, or return `None` for a `COMMENTED` review without a body.
///
/// GitHub creates such a review for every inline comment or reply posted on its
/// own, and the comment itself is already listed in its thread.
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

fn thread_xml(thread: ReviewThread, pending: &HashSet<u64>) -> ThreadXml {
    let fetched = u64::try_from(thread.comments.len()).unwrap_or(u64::MAX);
    let omitted = thread.comments_count.saturating_sub(fetched);

    ThreadXml {
        location: location(&thread),
        resolved: thread.is_resolved,
        outdated: thread.is_outdated,
        original_code: thread
            .diff_hunk
            .filter(|_| thread.is_outdated)
            .map(|hunk| last_lines(&hunk, HUNK_LINES)),
        omitted_comments_count: (omitted > 0).then_some(omitted),
        comment: thread
            .comments
            .into_iter()
            .map(|comment| comment_xml(comment, pending))
            .collect(),
    }
}

fn comment_xml(comment: ReviewComment, pending: &HashSet<u64>) -> CommentXml {
    let is_pending = comment
        .pull_request_review_id
        .is_some_and(|id| pending.contains(&id));

    CommentXml {
        id: comment.id,
        author: comment.user.map(|user| user.login),
        created_at: comment.created_at,
        pending: is_pending.then_some(true),
        body: comment.body,
    }
}

/// Format the thread's anchor, such as `src/lib.rs:4-9 (RIGHT)`.
///
/// Uses the original anchor when GitHub no longer reports a current one, and
/// only the path for a thread on a whole file.
fn location(thread: &ReviewThread) -> String {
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
