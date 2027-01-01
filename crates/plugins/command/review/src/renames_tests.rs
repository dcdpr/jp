use chrono::TimeZone as _;
use pretty_assertions::assert_eq;
use serde_json::{Value, json};

use super::*;

const JANE: &str = "Jane Doe <jane@example.com>";

fn at(minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 20, 10, minute, 0).unwrap()
}

/// Build a `review.json` fixture that stores `path` in every path-bearing field
/// (tracked paths, versions, comment/reply/move/draft anchors, approvals, and
/// `read_until`), alongside untouched comments on `docs/other.md` and on the
/// review itself.
fn stored(path: &str) -> Value {
    let on = |range: &str| json!({ "version": 1, "path": path, "range": range });

    json!({
        "format": 1,
        "revision": 7,
        "title": "Review",
        "author": JANE,
        "created_at": "2026-12-20T10:00:00Z",
        "paths": [path, "docs/other.md"],
        "versions": [
            {
                "number": 1,
                "created_at": "2026-12-20T10:00:00Z",
                "files": { path: "aaaa", "docs/other.md": "bbbb" }
            },
            {
                "number": 2,
                "created_at": "2026-12-20T10:05:00Z",
                "files": { path: null, "docs/other.md": "bbbb" }
            }
        ],
        "comments": [
            {
                "number": 1,
                "role": "reviewer",
                "author": JANE,
                "created_at": "2026-12-20T10:01:00Z",
                "anchor": on("3"),
                "body": "Too long.",
                "pass": 1,
                "replies": [{
                    "role": "assistant",
                    "author": "jp",
                    "created_at": "2026-12-20T10:02:00Z",
                    "body": "Like this?",
                    "verdict": "suggest",
                    "pass": 1,
                    "change": on("4"),
                    "reference": on("5"),
                    "suggestion": { "anchor": on("6"), "replacement": "Short." }
                }],
                "moves": [{
                    "from": on("2"),
                    "role": "reviewer",
                    "author": JANE,
                    "created_at": "2026-12-20T10:03:00Z",
                    "after": 0
                }],
                "draft_reply": {
                    "role": "reviewer",
                    "author": JANE,
                    "created_at": "2026-12-20T10:04:00Z",
                    "body": "Shorter still.",
                    "reference": on("7")
                }
            },
            {
                "number": 2,
                "role": "reviewer",
                "author": JANE,
                "created_at": "2026-12-20T10:01:00Z",
                "anchor": { "version": 1, "path": path },
                "body": "The whole file."
            },
            {
                "number": 3,
                "role": "reviewer",
                "author": JANE,
                "created_at": "2026-12-20T10:01:00Z",
                "anchor": { "version": 1, "path": "docs/other.md", "range": "1" },
                "body": "Another file."
            },
            {
                "number": 4,
                "role": "reviewer",
                "author": JANE,
                "created_at": "2026-12-20T10:01:00Z",
                "anchor": { "version": 1 },
                "body": "The review."
            }
        ],
        "last_comment": 4,
        "approvals": [{
            "number": 1,
            "author": JANE,
            "created_at": "2026-12-20T10:01:00Z",
            "anchor": on("1-2")
        }],
        "last_approval": 1,
        "read_until": {
            path: {
                "version": 1,
                "line": 9,
                "author": JANE,
                "created_at": "2026-12-20T10:01:00Z"
            }
        }
    })
}

fn review(path: &str) -> Review {
    serde_json::from_value(stored(path)).unwrap()
}

fn moved_files() -> Files {
    Files::from([
        ("docs/new.md".to_owned(), Some("cccc".to_owned()).into()),
        ("docs/other.md".to_owned(), Some("bbbb".to_owned()).into()),
    ])
}

fn rename(review: &mut Review, from: &str, to: &str, files: Files) -> Result<u32, Refusal> {
    review.rename(
        NewRename {
            from: from.to_owned(),
            to: to.to_owned(),
            role: Role::Assistant,
            author: "jp".to_owned(),
            created_at: at(10),
        },
        files,
    )
}

/// Comparing against a review started at the new path catches any field left
/// pointing at the old path.
#[test]
fn rename_rewrites_every_stored_path() {
    let mut renamed = review("docs/old.md");

    let version = rename(&mut renamed, "docs/old.md", "docs/new.md", moved_files()).unwrap();

    let mut expected = review("docs/new.md");
    expected.record(moved_files(), None, at(10));
    expected.renames.push(Rename {
        from: "docs/old.md".to_owned(),
        to: "docs/new.md".to_owned(),
        version: 3,
        role: Role::Assistant,
        author: "jp".to_owned(),
        created_at: at(10),
    });
    assert_eq!(version, 3);
    assert_eq!(
        serde_json::to_value(&renamed).unwrap(),
        serde_json::to_value(&expected).unwrap()
    );
}

/// Guard that the test fixture populates every path-bearing field.
#[test]
fn fixture_populates_every_path_field() {
    let text = stored("docs/old.md").to_string();

    // paths (1), versions (2), comment 1 anchor/reply(3)/move/draft (6),
    // comment 2 (1), approval (1), read_until (1).
    assert_eq!(text.matches("docs/old.md").count(), 12);
}

/// A rename always records a new version so later passes can report renames by
/// version range.
#[test]
fn rename_records_new_version_even_when_contents_unchanged() {
    let mut review = review("docs/old.md");
    let unchanged = Files::from([
        ("docs/new.md".to_owned(), None.into()),
        ("docs/other.md".to_owned(), Some("bbbb".to_owned()).into()),
    ]);

    let version = rename(&mut review, "docs/old.md", "docs/new.md", unchanged.clone()).unwrap();

    assert_eq!(version, 3);
    assert_eq!(review.version(2).unwrap().files, unchanged);
    assert_eq!(review.version(3).unwrap().files, unchanged);
}

#[test]
fn rename_rejects_untracked_source_and_already_tracked_destination() {
    let mut review = review("docs/old.md");
    let before = review.clone();

    assert_eq!(
        rename(&mut review, "docs/missing.md", "docs/new.md", moved_files()),
        Err(Refusal::Rename(RenameRefusal::Untracked(
            "docs/missing.md".to_owned(),
            vec!["docs/old.md".to_owned(), "docs/other.md".to_owned()]
        )))
    );
    assert_eq!(
        rename(&mut review, "docs/old.md", "docs/other.md", moved_files()),
        Err(Refusal::Rename(RenameRefusal::AlreadyTracked(
            "docs/other.md".to_owned()
        )))
    );
    assert_eq!(
        rename(&mut review, "docs/old.md", "docs/old.md", moved_files()),
        Err(Refusal::Rename(RenameRefusal::AlreadyTracked(
            "docs/old.md".to_owned()
        )))
    );
    assert_eq!(review, before);
}

#[test]
fn closed_review_rejects_rename() {
    let mut review = review("docs/old.md");
    review.close(at(9)).unwrap();
    let before = review.clone();

    assert_eq!(
        rename(&mut review, "docs/old.md", "docs/new.md", moved_files()),
        Err(Refusal::Closed)
    );
    assert_eq!(review, before);
}

#[test]
fn former_path_resolves_to_current_tracked_path() {
    let mut review = review("docs/old.md");
    rename(&mut review, "docs/old.md", "docs/new.md", moved_files()).unwrap();

    assert_eq!(review.resolve_path("docs/old.md"), Some("docs/new.md"));
    assert_eq!(review.resolve_path("docs/new.md"), Some("docs/new.md"));
    assert_eq!(review.resolve_path("docs/never.md"), None);
    assert_eq!(
        review
            .resolve_tracked_path(
                Utf8Path::new("/work"),
                Utf8Path::new("/work/docs"),
                &[],
                "old.md"
            )
            .as_deref(),
        Some("docs/new.md")
    );
}

#[test]
fn renamed_between_filters_to_exclusive_after_and_inclusive_until() {
    let mut review = review("docs/old.md");
    rename(&mut review, "docs/old.md", "docs/new.md", moved_files()).unwrap();
    let between = |after, until| -> Vec<&str> {
        review
            .renamed_between(after, until)
            .map(|rename| rename.to.as_str())
            .collect()
    };

    assert_eq!(between(2, 3), ["docs/new.md"]);
    assert_eq!(between(1, 4), ["docs/new.md"]);
    assert_eq!(between(3, 4), Vec::<&str>::new());
    assert_eq!(between(1, 2), Vec::<&str>::new());
}
