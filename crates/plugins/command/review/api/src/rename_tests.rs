use std::fmt::Debug;

use pretty_assertions::assert_eq;
use serde::{Serialize, de::DeserializeOwned};

use super::*;

/// Assert that `value` is written as `json` exactly, and read back from it.
fn pinned<T: Serialize + DeserializeOwned + PartialEq + Debug>(value: &T, json: &str) {
    assert_eq!(serde_json::to_string(value).unwrap(), json);
    assert_eq!(&serde_json::from_str::<T>(json).unwrap(), value);
}

fn rename(from: &str, to: &str, version: u32) -> Rename {
    Rename {
        from: from.to_owned(),
        to: to.to_owned(),
        version,
        role: Role::Reviewer,
        author: "Jane Doe <jane@example.com>".to_owned(),
        created_at: DateTime::parse_from_rfc3339("2026-11-17T10:00:00Z")
            .unwrap()
            .to_utc(),
    }
}

fn files(paths: &[&str]) -> Vec<String> {
    paths.iter().map(|path| (*path).to_owned()).collect()
}

#[test]
fn rename_round_trips_json() {
    pinned(
        &rename("docs/old.md", "docs/new.md", 5),
        concat!(
            r#"{"from":"docs/old.md","to":"docs/new.md","version":5,"role":"reviewer","#,
            r#""author":"Jane Doe <jane@example.com>","created_at":"2026-11-17T10:00:00Z"}"#,
        ),
    );
}

#[test]
fn renamed_response_round_trips_json() {
    pinned(
        &Renamed {
            review: "R-1h4k2m9".to_owned(),
            from: "docs/old.md".to_owned(),
            to: "docs/new.md".to_owned(),
            version: 5,
        },
        r#"{"review":"R-1h4k2m9","from":"docs/old.md","to":"docs/new.md","version":5}"#,
    );
}

#[test]
fn resolve_path_returns_tracked_path_directly() {
    let files = files(&["docs/a.md", "docs/b.md"]);

    assert_eq!(resolve_path(&files, &[], "docs/b.md"), Some("docs/b.md"));
}

#[test]
fn resolve_path_follows_chained_renames() {
    let files = files(&["docs/c.md", "docs/other.md"]);
    let renames = [
        rename("docs/a.md", "docs/b.md", 2),
        rename("docs/b.md", "docs/c.md", 4),
    ];

    assert_eq!(
        resolve_path(&files, &renames, "docs/a.md"),
        Some("docs/c.md")
    );
    assert_eq!(
        resolve_path(&files, &renames, "docs/b.md"),
        Some("docs/c.md")
    );
}

#[test]
fn resolve_path_returns_none_for_untracked_path() {
    let files = files(&["docs/b.md"]);
    let renames = [rename("docs/a.md", "docs/b.md", 2)];

    assert_eq!(resolve_path(&files, &renames, "docs/z.md"), None);
}

/// When a file is renamed away and back to its original path, both paths
/// resolve to the current tracked path.
#[test]
fn resolve_path_handles_rename_back_to_original_path() {
    let files = files(&["docs/a.md"]);
    let renames = [
        rename("docs/a.md", "docs/b.md", 2),
        rename("docs/b.md", "docs/a.md", 3),
    ];

    assert_eq!(
        resolve_path(&files, &renames, "docs/a.md"),
        Some("docs/a.md")
    );
    assert_eq!(
        resolve_path(&files, &renames, "docs/b.md"),
        Some("docs/a.md")
    );
}
