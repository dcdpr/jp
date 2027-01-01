use chrono::TimeZone as _;
use pretty_assertions::assert_eq;
use serde_json::{Value, json};

use super::*;

const JANE: &str = "Jane Doe <jane@example.com>";

fn at(minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 20, 10, minute, 0).unwrap()
}

/// A review of the file `path` and of `docs/other.md` as `review.json` holds
/// it, with `path` in every place a review stores a path: the tracked paths,
/// two versions, a comment on a range whose reply carries a change, a
/// reference, and a suggestion, a recorded move, a draft reply, a comment on
/// the file, an approval, and how far the file was read.
///
/// Comments on `docs/other.md` and on the review stand beside them.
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

/// The working tree after `docs/old.md` moved to `docs/new.md`.
fn moved() -> Files {
    Files::from([
        ("docs/new.md".to_owned(), Some("cccc".to_owned())),
        ("docs/other.md".to_owned(), Some("bbbb".to_owned())),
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

/// A renamed review reads as one that tracked the file under its new path from
/// the start, with the rename and the version it recorded added.
///
/// A path the rename left behind, in any field, fails the comparison.
#[test]
fn a_rename_replaces_the_path_everywhere_the_review_stores_one() {
    let mut renamed = review("docs/old.md");

    let version = rename(&mut renamed, "docs/old.md", "docs/new.md", moved()).unwrap();

    let mut expected = review("docs/new.md");
    expected.record(moved(), None, at(10));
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

/// The fixture holds the path in each place [`Review::rename`] has to reach,
/// which the test above relies on.
#[test]
fn the_fixture_stores_the_path_in_every_place_a_review_does() {
    let text = stored("docs/old.md").to_string();

    // The tracked paths, two versions, four anchors on comment 1's reply and
    // move, its own and its draft reply's, comment 2's, the approval's, and
    // the key of `read_until`.
    assert_eq!(text.matches("docs/old.md").count(), 12);
}

/// A file moved without a change holds what the latest version does, and the
/// rename still records a version: every version from it on was recorded after
/// the rename.
#[test]
fn a_rename_records_a_version_even_when_the_files_are_unchanged() {
    let mut review = review("docs/old.md");
    let unchanged = Files::from([
        ("docs/new.md".to_owned(), None),
        ("docs/other.md".to_owned(), Some("bbbb".to_owned())),
    ]);

    let version = rename(&mut review, "docs/old.md", "docs/new.md", unchanged.clone()).unwrap();

    assert_eq!(version, 3);
    assert_eq!(review.version(2).unwrap().files, unchanged);
    assert_eq!(review.version(3).unwrap().files, unchanged);
}

#[test]
fn only_a_tracked_file_is_renamed_and_only_to_an_untracked_path() {
    let mut review = review("docs/old.md");
    let before = review.clone();

    assert_eq!(
        rename(&mut review, "docs/missing.md", "docs/new.md", moved()),
        Err(Refusal::Rename(RenameRefusal::Untracked(
            "docs/missing.md".to_owned(),
            vec!["docs/old.md".to_owned(), "docs/other.md".to_owned()]
        )))
    );
    assert_eq!(
        rename(&mut review, "docs/old.md", "docs/other.md", moved()),
        Err(Refusal::Rename(RenameRefusal::AlreadyTracked(
            "docs/other.md".to_owned()
        )))
    );
    assert_eq!(
        rename(&mut review, "docs/old.md", "docs/old.md", moved()),
        Err(Refusal::Rename(RenameRefusal::AlreadyTracked(
            "docs/old.md".to_owned()
        )))
    );
    assert_eq!(review, before);
}

#[test]
fn a_closed_review_takes_no_rename() {
    let mut review = review("docs/old.md");
    review.close(at(9)).unwrap();
    let before = review.clone();

    assert_eq!(
        rename(&mut review, "docs/old.md", "docs/new.md", moved()),
        Err(Refusal::Closed)
    );
    assert_eq!(review, before);
}

#[test]
fn a_path_a_file_had_before_a_rename_still_names_it() {
    let mut review = review("docs/old.md");
    rename(&mut review, "docs/old.md", "docs/new.md", moved()).unwrap();

    assert_eq!(review.current("docs/old.md"), Some("docs/new.md"));
    assert_eq!(review.current("docs/new.md"), Some("docs/new.md"));
    assert_eq!(review.current("docs/never.md"), None);
    assert_eq!(
        review
            .tracked(
                Utf8Path::new("/work"),
                Utf8Path::new("/work/docs"),
                "old.md"
            )
            .as_deref(),
        Some("docs/new.md")
    );
}

/// A reader of one version is told of the renames recorded after it, up to the
/// version it reads next.
#[test]
fn the_renames_between_two_versions_are_those_recorded_after_the_first() {
    let mut review = review("docs/old.md");
    rename(&mut review, "docs/old.md", "docs/new.md", moved()).unwrap();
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
