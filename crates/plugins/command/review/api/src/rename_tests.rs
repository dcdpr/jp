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
fn a_rename_names_both_paths_and_its_version() {
    pinned(
        &rename("docs/old.md", "docs/new.md", 5),
        concat!(
            r#"{"from":"docs/old.md","to":"docs/new.md","version":5,"role":"reviewer","#,
            r#""author":"Jane Doe <jane@example.com>","created_at":"2026-11-17T10:00:00Z"}"#,
        ),
    );
}

#[test]
fn recording_a_rename_answers_the_version_it_recorded() {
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
fn a_tracked_path_names_itself() {
    let files = files(&["docs/a.md", "docs/b.md"]);

    assert_eq!(current_name(&files, &[], "docs/b.md"), Some("docs/b.md"));
}

#[test]
fn a_former_path_names_the_file_it_became() {
    let files = files(&["docs/c.md", "docs/other.md"]);
    let renames = [
        rename("docs/a.md", "docs/b.md", 2),
        rename("docs/b.md", "docs/c.md", 4),
    ];

    assert_eq!(
        current_name(&files, &renames, "docs/a.md"),
        Some("docs/c.md")
    );
    assert_eq!(
        current_name(&files, &renames, "docs/b.md"),
        Some("docs/c.md")
    );
}

#[test]
fn a_path_never_tracked_names_no_file() {
    let files = files(&["docs/b.md"]);
    let renames = [rename("docs/a.md", "docs/b.md", 2)];

    assert_eq!(current_name(&files, &renames, "docs/z.md"), None);
}

/// A file renamed back to a path it had before is tracked under that path, so
/// the path names it directly, and the path in between leads back to it.
#[test]
fn a_path_tracked_again_names_the_file_tracked_now() {
    let files = files(&["docs/a.md"]);
    let renames = [
        rename("docs/a.md", "docs/b.md", 2),
        rename("docs/b.md", "docs/a.md", 3),
    ];

    assert_eq!(
        current_name(&files, &renames, "docs/a.md"),
        Some("docs/a.md")
    );
    assert_eq!(
        current_name(&files, &renames, "docs/b.md"),
        Some("docs/a.md")
    );
}
