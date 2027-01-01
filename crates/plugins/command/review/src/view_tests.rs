use chrono::{DateTime, TimeZone as _, Utc};
use pretty_assertions::assert_eq;

use super::*;
use crate::{
    model::{BASE_LABEL, FileContent, Files},
    render,
};

fn at() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 17, 10, 0, 0).unwrap()
}

fn id() -> ReviewId {
    "R-1h4k2m9".parse().unwrap()
}

/// The entry of a text file held in the blob `hash`.
fn blob(hash: &str) -> FileEntry {
    Some(hash.to_owned()).into()
}

fn renamed(hash: &str, from: &str) -> FileEntry {
    FileEntry {
        from: Some(from.to_owned()),
        ..blob(hash)
    }
}

fn binary(hash: &str) -> FileEntry {
    FileEntry::new(FileContent::Binary(hash.to_owned()))
}

fn files<const N: usize>(entries: [(&str, FileEntry); N]) -> Files {
    entries
        .into_iter()
        .map(|(path, entry)| (path.to_owned(), entry))
        .collect()
}

/// A review of a comparison whose third version renamed two files, one of them
/// edited, and changed a binary one.
fn renaming() -> (Review, Texts) {
    let mut review = Review::new("Branch".to_owned(), "Jane".to_owned(), at(), vec![]);
    let base = review.record(
        files([
            ("logo.png", binary("1b2c")),
            ("moved.rs", blob("m0")),
            ("old.rs", blob("o0")),
        ]),
        Some(BASE_LABEL),
        at(),
    );
    review.record_against(
        files([("logo.png", binary("aaaa")), ("old.rs", blob("o1"))]),
        base,
        at(),
    );
    review.record_against(
        files([
            ("kept.rs", renamed("m0", "moved.rs")),
            ("logo.png", binary("bbbb")),
            ("new.rs", renamed("o2", "old.rs")),
        ]),
        base,
        at(),
    );
    let texts = Texts::from([
        ("m0".to_owned(), "moved\n".to_owned()),
        ("o0".to_owned(), "one\n".to_owned()),
        ("o1".to_owned(), "one\ntwo\n".to_owned()),
        ("o2".to_owned(), "one\nTWO\n".to_owned()),
    ]);

    (review, texts)
}

#[test]
fn a_renamed_file_is_compared_with_itself_under_its_earlier_path() {
    let (review, texts) = renaming();

    let diff = changes(id(), &review, [2, 3], None, &texts);

    assert_eq!(diff.files, vec![
        wire::FileDiff {
            path: "kept.rs".to_owned(),
            from: Some("moved.rs".to_owned()),
            change: wire::Change::Renamed,
            binary: false,
            diff: String::new(),
            added: vec![],
            removed: vec![],
        },
        wire::FileDiff {
            path: "logo.png".to_owned(),
            from: None,
            change: wire::Change::Modified,
            binary: true,
            diff: String::new(),
            added: vec![],
            removed: vec![],
        },
        wire::FileDiff {
            path: "new.rs".to_owned(),
            from: Some("old.rs".to_owned()),
            change: wire::Change::Modified,
            binary: false,
            diff: "@@ -1,2 +1,2 @@\n one\n-two\n+TWO\n".to_owned(),
            added: vec![[4, 7]],
            removed: vec![],
        },
    ]);
    assert_eq!(
        render::diff(&diff),
        "--- v2/moved.rs\n+++ v3/kept.rs\nBinary files v2/logo.png and v3/logo.png differ\n--- \
         v2/old.rs\n+++ v3/new.rs\n@@ -1,2 +1,2 @@\n one\n-two\n+TWO\n"
    );
}

#[test]
fn one_file_of_a_diff_is_named_by_its_path_in_either_version() {
    let (review, texts) = renaming();
    let paths = |only: &str| -> Vec<String> {
        changes(id(), &review, [2, 3], Some(only), &texts)
            .files
            .into_iter()
            .map(|file| file.path)
            .collect()
    };

    assert_eq!(paths("old.rs"), ["new.rs"]);
    assert_eq!(paths("new.rs"), ["new.rs"]);
    assert_eq!(paths("other.rs"), [] as [&str; 0]);
}

/// The base version holds what each file is compared with, at the path it has
/// there.
#[test]
fn a_version_is_compared_with_its_base_by_each_files_path_there() {
    let (review, texts) = renaming();

    let diff = changes(id(), &review, [1, 3], None, &texts);

    assert_eq!(
        render::diff(&diff),
        "--- v1/moved.rs\n+++ v3/kept.rs\nBinary files v1/logo.png and v3/logo.png differ\n--- \
         v1/old.rs\n+++ v3/new.rs\n@@ -1 +1,2 @@\n one\n+TWO\n"
    );
    assert_eq!(
        change_blobs(&review, [1, 3]),
        BTreeSet::from(["m0", "o0", "o2"])
    );
}
