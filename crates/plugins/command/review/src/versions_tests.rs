use chrono::TimeZone as _;
use pretty_assertions::assert_eq;

use super::*;
use crate::model::BASE_LABEL;

fn at() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 17, 10, 0, 0).unwrap()
}

/// The entry of a text file held in the blob `hash`.
fn blob(hash: &str) -> FileEntry {
    Some(hash.to_owned()).into()
}

/// The entry of a text file held in the blob `hash`, renamed from `from`.
fn renamed(hash: &str, from: &str) -> FileEntry {
    FileEntry {
        from: Some(from.to_owned()),
        ..blob(hash)
    }
}

fn files<const N: usize>(entries: [(&str, FileEntry); N]) -> Files {
    entries
        .into_iter()
        .map(|(path, entry)| (path.to_owned(), entry))
        .collect()
}

/// A review that names `paths`, with no versions yet.
fn review(paths: &[&str]) -> Review {
    Review::new(
        "Review".to_owned(),
        "Jane".to_owned(),
        at(),
        paths.iter().map(|path| (*path).to_owned()).collect(),
    )
}

#[test]
fn a_version_lists_the_named_files_first_in_the_order_they_were_named() {
    let mut review = review(&["b.md", "a.md"]);
    review.record(
        files([
            ("a.md", blob("aaaa")),
            ("b.md", blob("bbbb")),
            ("c.md", blob("cccc")),
        ]),
        None,
        at(),
    );

    assert_eq!(review.files(1), ["b.md", "a.md", "c.md"]);
    assert_eq!(review.latest_files(), ["b.md", "a.md", "c.md"]);
    assert_eq!(review.known_files(), ["a.md", "b.md", "c.md"]);
    assert_eq!(review.files(2), [] as [&str; 0]);
}

/// A version labelled `base` in a review of named files is the earliest state
/// of the files, which later versions follow.
#[test]
fn the_base_of_named_files_is_a_version_like_any_other() {
    let mut review = review(&["a.md"]);
    review.record(files([("a.md", blob("aaaa"))]), Some(BASE_LABEL), at());
    review.record(files([("a.md", blob("bbbb"))]), None, at());

    assert!(!review.is_base(1));
    assert_eq!(review.base(), Some(1));
    assert_eq!(review.path_in(1, "a.md", 2), Some("a.md".to_owned()));
    assert_eq!(review.path_in(2, "a.md", 1), Some("a.md".to_owned()));
    assert_eq!(review.path_in(1, "b.md", 2), None);
}

#[test]
fn a_version_reads_a_file_it_leaves_out_from_its_base() {
    let mut review = review(&[]);
    let base = review.record(
        files([
            ("a.rs", blob("a0")),
            ("b.rs", blob("b0")),
            ("old.rs", blob("o0")),
        ]),
        Some(BASE_LABEL),
        at(),
    );
    let version = review.record_against(
        files([("a.rs", blob("a1")), ("new.rs", renamed("o0", "old.rs"))]),
        base,
        at(),
    );

    assert_eq!((base, version), (1, 2));
    assert!(review.is_base(1));
    assert!(!review.is_base(2));
    assert_eq!(review.base(), Some(1));
    assert_eq!(review.blob(2, "a.rs"), Some("a1"));
    assert_eq!(review.blob(2, "b.rs"), Some("b0"));
    assert_eq!(review.files(2), ["a.rs", "new.rs"]);
    // `old.rs` is `new.rs` in version 2, not a file it left out.
    assert_eq!(review.entry(2, "old.rs"), None);
    assert_eq!(review.blob(1, "old.rs"), Some("o0"));
    assert_eq!(review.entry(2, "other.rs"), None);
}

#[test]
fn a_file_is_followed_through_a_rename_by_its_path_in_the_base() {
    let mut review = review(&[]);
    let base = review.record(files([("old.rs", blob("o0"))]), Some(BASE_LABEL), at());
    review.record_against(files([("old.rs", blob("o1"))]), base, at());
    review.record_against(files([("new.rs", renamed("o1", "old.rs"))]), base, at());
    review.record_against(files([("newer.rs", renamed("o2", "old.rs"))]), base, at());

    assert_eq!(review.path_in(2, "old.rs", 3), Some("new.rs".to_owned()));
    assert_eq!(review.path_in(2, "old.rs", 4), Some("newer.rs".to_owned()));
    assert_eq!(review.path_in(4, "newer.rs", 2), Some("old.rs".to_owned()));
    assert_eq!(review.path_in(3, "new.rs", 3), Some("new.rs".to_owned()));
    assert_eq!(review.path_in(2, "other.rs", 4), None);
}

/// A version that lists nothing at the path holds the base's file there.
#[test]
fn a_rename_taken_back_is_followed_to_the_path_the_base_holds() {
    let mut review = review(&[]);
    let base = review.record(files([("old.rs", blob("o0"))]), Some(BASE_LABEL), at());
    review.record_against(files([("new.rs", renamed("o0", "old.rs"))]), base, at());
    review.record_against(files([]), base, at());

    assert_eq!(review.path_in(2, "new.rs", 3), Some("old.rs".to_owned()));
    assert_eq!(review.blob(3, "old.rs"), Some("o0"));
    assert_eq!(review.path_in(3, "old.rs", 2), Some("new.rs".to_owned()));
}

#[test]
fn a_file_is_found_in_the_base_at_the_path_it_was_renamed_from() {
    let mut review = review(&[]);
    let base = review.record(
        files([
            ("a.rs", blob("a0")),
            ("added.rs", None.into()),
            ("old.rs", blob("o0")),
        ]),
        Some(BASE_LABEL),
        at(),
    );
    review.record_against(
        files([
            ("a.rs", blob("a1")),
            ("added.rs", blob("x1")),
            ("new.rs", renamed("o1", "old.rs")),
        ]),
        base,
        at(),
    );

    assert_eq!(review.path_in(2, "new.rs", 1), Some("old.rs".to_owned()));
    assert_eq!(review.path_in(2, "a.rs", 1), Some("a.rs".to_owned()));
    // The base holds no file the branch added.
    assert_eq!(review.path_in(2, "added.rs", 1), None);
    assert_eq!(review.path_in(1, "old.rs", 2), Some("new.rs".to_owned()));
    assert_eq!(review.path_in(1, "a.rs", 2), Some("a.rs".to_owned()));
}

#[test]
fn a_file_of_one_base_is_found_in_the_versions_of_the_base_that_replaced_it() {
    let mut review = review(&[]);
    let first = review.record(
        files([("a.rs", blob("a0")), ("old.rs", blob("o0"))]),
        Some(BASE_LABEL),
        at(),
    );
    review.record_against(
        files([("a.rs", blob("a1")), ("new.rs", renamed("o1", "old.rs"))]),
        first,
        at(),
    );
    let second = review.record(
        files([("a.rs", blob("a0")), ("old.rs", blob("o9"))]),
        Some(BASE_LABEL),
        at(),
    );
    review.record_against(files([("new.rs", renamed("o1", "old.rs"))]), second, at());

    assert_eq!((first, second), (1, 3));
    assert_eq!(review.path_in(1, "old.rs", 3), Some("old.rs".to_owned()));
    assert_eq!(review.path_in(1, "old.rs", 4), Some("new.rs".to_owned()));
    // Version 4 leaves `a.rs` out: it holds what its base does.
    assert_eq!(review.path_in(1, "a.rs", 4), Some("a.rs".to_owned()));
    assert_eq!(review.path_in(2, "new.rs", 3), Some("old.rs".to_owned()));
    assert_eq!(review.path_in(2, "new.rs", 4), Some("new.rs".to_owned()));
}

#[test]
fn the_files_of_two_versions_pair_by_file_whatever_their_paths() {
    let mut review = review(&[]);
    let base = review.record(
        files([
            ("added.rs", None.into()),
            ("gone.rs", blob("g0")),
            ("old.rs", blob("o0")),
        ]),
        Some(BASE_LABEL),
        at(),
    );
    review.record_against(
        files([("gone.rs", blob("g1")), ("old.rs", blob("o1"))]),
        base,
        at(),
    );
    review.record_against(
        files([
            ("added.rs", blob("x1")),
            ("gone.rs", None.into()),
            ("new.rs", renamed("o1", "old.rs")),
        ]),
        base,
        at(),
    );
    let path = |path: &str| Some(path.to_owned());

    assert_eq!(review.pairs(2, 3), [
        (path("added.rs"), path("added.rs")),
        (path("gone.rs"), path("gone.rs")),
        (path("old.rs"), path("new.rs")),
    ]);
    assert_eq!(review.pairs(3, 2), [
        (path("gone.rs"), path("gone.rs")),
        (path("new.rs"), path("old.rs")),
        (path("added.rs"), path("added.rs")),
    ]);
}

#[test]
fn the_files_of_two_versions_of_named_files_pair_in_the_order_they_were_named() {
    let mut review = review(&["b.md", "a.md"]);
    review.record(
        files([("a.md", blob("aaaa")), ("b.md", None.into())]),
        None,
        at(),
    );
    review.record(
        files([("a.md", blob("aaab")), ("b.md", blob("bbbb"))]),
        None,
        at(),
    );
    let path = |path: &str| Some(path.to_owned());

    assert_eq!(review.pairs(1, 2), [
        (path("b.md"), path("b.md")),
        (path("a.md"), path("a.md")),
    ]);
}
