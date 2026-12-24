use jp_github::models::User;
use pretty_assertions::assert_eq;

use super::*;

fn review(id: u64, login: &str, state: ReviewState, body: &str) -> Review {
    Review {
        id,
        node_id: String::new(),
        state,
        body: Some(body.to_owned()),
        html_url: None,
        user: Some(User {
            login: login.to_owned(),
        }),
    }
}

fn comment(id: u64, login: &str, body: &str) -> ReviewComment {
    ReviewComment {
        id,
        pull_request_review_id: None,
        path: "src/lib.rs".to_owned(),
        line: None,
        side: None,
        start_line: None,
        start_side: None,
        original_line: None,
        original_side: None,
        original_start_line: None,
        original_start_side: None,
        in_reply_to_id: None,
        body: body.to_owned(),
        user: Some(User {
            login: login.to_owned(),
        }),
        created_at: Some("2026-12-01T10:00:00Z".parse().unwrap()),
        outdated: false,
        pending: false,
    }
}

fn thread(line: u64, comments: Vec<ReviewComment>) -> ReviewThread {
    ReviewThread {
        path: "src/lib.rs".to_owned(),
        is_file_level: false,
        is_resolved: false,
        is_outdated: false,
        line: Some(line),
        start_line: None,
        original_line: Some(line),
        original_start_line: None,
        side: Some(Side::Right),
        start_side: None,
        diff_hunk: Some("@@ -1 +1,2 @@\n fn a() {}\n+fn b() {}".to_owned()),
        comments_count: comments.len() as u64,
        comments,
    }
}

#[test]
fn threads_list_their_replies_and_mark_pending_comments() {
    let reviews = vec![
        review(1, "alice", ReviewState::ChangesRequested, "Two issues."),
        review(2, "bob", ReviewState::Commented, ""),
        review(3, "bob", ReviewState::Pending, ""),
        review(4, "alice", ReviewState::Approved, ""),
    ];
    let mut draft = comment(102, "bob", "Not sent yet.");
    draft.pending = true;
    let threads = vec![thread(12, vec![
        comment(100, "alice", "Rename this."),
        comment(101, "bob", "Done."),
        draft,
    ])];

    let xml = format_reviews(42, reviews, threads, 1).unwrap();

    assert_eq!(xml, indoc::indoc! {"
        ```xml
        <Reviews>
          <number>42</number>
          <threads_count>1</threads_count>
          <unresolved_threads_count>1</unresolved_threads_count>
          <threads_page>1</threads_page>
          <threads_per_page>20</threads_per_page>
          <review>
            <author>alice</author>
            <state>CHANGES_REQUESTED</state>
            <body>Two issues.</body>
          </review>
          <review>
            <author>bob</author>
            <state>PENDING</state>
          </review>
          <review>
            <author>alice</author>
            <state>APPROVED</state>
          </review>
          <thread>
            <location>src/lib.rs:12 (RIGHT)</location>
            <resolved>false</resolved>
            <outdated>false</outdated>
            <comment>
              <id>100</id>
              <author>alice</author>
              <created_at>2026-12-01T10:00:00Z</created_at>
              <body>Rename this.</body>
            </comment>
            <comment>
              <id>101</id>
              <author>bob</author>
              <created_at>2026-12-01T10:00:00Z</created_at>
              <body>Done.</body>
            </comment>
            <comment>
              <id>102</id>
              <author>bob</author>
              <created_at>2026-12-01T10:00:00Z</created_at>
              <pending>true</pending>
              <body>Not sent yet.</body>
            </comment>
          </thread>
        </Reviews>
        ```"});
}

#[test]
fn an_outdated_thread_shows_its_original_anchor_and_code() {
    let mut outdated = thread(12, vec![comment(100, "alice", "Rename this.")]);
    outdated.is_resolved = true;
    outdated.is_outdated = true;
    outdated.line = None;
    outdated.original_line = Some(30);
    outdated.original_start_line = Some(29);
    outdated.side = Some(Side::Left);
    outdated.start_side = Some(Side::Left);
    outdated.diff_hunk = Some(
        "@@ -21,10 +21,2 @@\n-line 21\n-line 22\n-line 23\n-line 24\n-line 25\n-line 26\n-line \
         27\n-line 28\n-line 29\n-line 30"
            .to_owned(),
    );

    let xml = format_reviews(42, vec![], vec![outdated], 1).unwrap();

    assert_eq!(xml, indoc::indoc! {"
        ```xml
        <Reviews>
          <number>42</number>
          <threads_count>1</threads_count>
          <unresolved_threads_count>0</unresolved_threads_count>
          <threads_page>1</threads_page>
          <threads_per_page>20</threads_per_page>
          <thread>
            <location>src/lib.rs:29-30 (LEFT)</location>
            <resolved>true</resolved>
            <outdated>true</outdated>
            <original_code>-line 23
        -line 24
        -line 25
        -line 26
        -line 27
        -line 28
        -line 29
        -line 30</original_code>
            <comment>
              <id>100</id>
              <author>alice</author>
              <created_at>2026-12-01T10:00:00Z</created_at>
              <body>Rename this.</body>
            </comment>
          </thread>
        </Reviews>
        ```"});
}

#[test]
fn a_file_level_thread_is_located_by_its_path_alone() {
    let mut file = thread(1, vec![]);
    file.is_file_level = true;

    assert_eq!(format_thread_location(&file), "src/lib.rs");
}

#[test]
fn a_thread_with_more_comments_than_fetched_reports_how_many_are_missing() {
    let mut long = thread(12, vec![comment(100, "alice", "Rename this.")]);
    long.comments_count = 140;

    let xml = thread_xml(long);

    assert_eq!(xml.omitted_comments_count, Some(139));
}

#[test]
fn a_later_page_lists_the_remaining_threads_without_the_reviews() {
    let reviews = vec![review(1, "alice", ReviewState::Approved, "Nice.")];
    let threads = (1..=21).map(|line| thread(line, vec![])).collect();

    let xml = format_reviews(42, reviews, threads, 2).unwrap();

    assert_eq!(xml, indoc::indoc! {"
        ```xml
        <Reviews>
          <number>42</number>
          <threads_count>21</threads_count>
          <unresolved_threads_count>21</unresolved_threads_count>
          <threads_page>2</threads_page>
          <threads_per_page>20</threads_per_page>
          <thread>
            <location>src/lib.rs:21 (RIGHT)</location>
            <resolved>false</resolved>
            <outdated>false</outdated>
          </thread>
        </Reviews>
        ```"});
}
