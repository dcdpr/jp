use camino_tempfile::Utf8TempDir;
use chrono::TimeZone as _;
use jp_review_api as wire;
use pretty_assertions::assert_eq;
use serde_json::{Value, json};

use super::*;
use crate::{
    anchor::Anchor,
    cmd::load,
    compare::Change,
    id::ReviewId,
    model::{Content, NewComment, Role},
    render,
    store::{Store, hash, hash_bytes},
    text::Range,
    view,
};

fn at() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 17, 10, 0, 0).unwrap()
}

fn id() -> ReviewId {
    "R-1h4k2m9".parse().unwrap()
}

fn text(content: &str) -> Side {
    Side::Text(content.to_owned())
}

fn entry(content: &str) -> FileEntry {
    Some(hash(content)).into()
}

fn files<const N: usize>(entries: [(&str, FileEntry); N]) -> Files {
    entries
        .into_iter()
        .map(|(path, entry)| (path.to_owned(), entry))
        .collect()
}

fn change(path: &str, before: Side, after: Side) -> Change {
    Change {
        path: path.to_owned(),
        renamed_from: None,
        before,
        after,
    }
}

struct Fixed(Vec<Change>);

impl Compare for Fixed {
    fn changes(
        &self,
        _root: &Utf8Path,
        _excluded: Option<&Utf8Path>,
    ) -> Result<Vec<Change>, String> {
        Ok(self.0.clone())
    }
}

struct ComparisonFixture {
    root: Utf8TempDir,
    blobs: Blobs,
    review: Review,
}

impl ComparisonFixture {
    fn new() -> Self {
        let root = Utf8TempDir::new().unwrap();
        let blobs = Store::new(root.path().join(".store")).blobs(id());
        let review = Review::new("Branch".to_owned(), "Jane".to_owned(), at(), vec![]);

        Self {
            root,
            blobs,
            review,
        }
    }

    /// Record the working tree while the comparison finds `changes`, returning
    /// the number of the version holding it.
    fn record(&mut self, changes: Vec<Change>) -> u32 {
        let options = Options::default();
        let store = self.root.path().join(".store");
        let tree = Tree::new(self.root.path(), &options, &store);

        tree.capture_comparison(&self.review, &Fixed(changes))
            .unwrap()
            .store(&mut self.review, &self.blobs, at())
            .unwrap()
    }

    /// Whether recording the working tree would add anything while the
    /// comparison finds `changes`.
    fn differs(&self, changes: Vec<Change>) -> bool {
        let options = Options::default();
        let store = self.root.path().join(".store");
        let tree = Tree::new(self.root.path(), &options, &store);

        tree.capture_comparison(&self.review, &Fixed(changes))
            .unwrap()
            .differs(&self.review)
    }

    /// Open a comment of the assistant's on `target` in `version`, returning
    /// its number.
    fn comment(&mut self, version: u32, target: Target) -> u32 {
        self.review
            .add_comment(NewComment {
                role: Role::Assistant,
                author: "jp".to_owned(),
                created_at: at(),
                content: Content {
                    anchor: Anchor { version, target },
                    body: "Check this.".to_owned(),
                    suggestion: None,
                    question: false,
                },
            })
            .unwrap()
    }

    /// Where comment `number` falls when version `shown` is shown.
    fn placed(&self, number: u32, shown: u32) -> Option<wire::Placed> {
        let texts = load(&self.blobs, view::blobs_needed(&self.review, shown)).unwrap();
        let detail = view::detail(id(), &self.review, shown, &texts);
        let comment = detail
            .comments
            .into_iter()
            .find(|comment| comment.id == format!("R-1h4k2m9#{number}"))
            .unwrap();

        comment.anchor.projected
    }

    /// Render the unified diff between versions `from` and `to`.
    fn diff(&self, from: u32, to: u32) -> String {
        let span = [from, to];
        let texts = load(&self.blobs, view::change_blobs(&self.review, span)).unwrap();

        render::diff(&view::changes(id(), &self.review, span, None, &texts))
    }
}

fn lines(path: &str, range: &str) -> Target {
    Target::Range(path.to_owned(), range.parse::<Range>().unwrap())
}

#[test]
fn the_working_tree_changed_once_a_tracked_file_differs_from_the_latest_version() {
    let root = Utf8TempDir::new().unwrap();
    fs::write(root.path().join("a.md"), "one\n").unwrap();
    let mut review = Review::new("t".to_owned(), "Jane".to_owned(), at(), vec![
        "a.md".to_owned(),
        "b.md".to_owned(),
    ]);
    let options = Options::default();
    let store = Store::new(root.path().join("store"));
    let tree = Tree::new(root.path(), &options, store.dir());
    assert_eq!(tree.changed(&review), Ok(true));

    let blobs = store.blobs(id());
    tree.record(&mut review, &blobs, at()).unwrap();
    assert_eq!(tree.changed(&review), Ok(false));

    fs::write(root.path().join("b.md"), "new\n").unwrap();
    assert_eq!(tree.changed(&review), Ok(true));
}

#[test]
fn the_working_tree_records_a_missing_file_as_absent() {
    let root = Utf8TempDir::new().unwrap();
    fs::write(root.path().join("a.md"), "one\n").unwrap();

    let contents = working_tree(root.path(), &["a.md".to_owned(), "gone.md".to_owned()]).unwrap();

    assert_eq!(
        contents,
        Contents::from([
            ("a.md".to_owned(), text("one\n")),
            ("gone.md".to_owned(), Side::Absent),
        ])
    );
}

/// Binary files record only a hash so snapshots detect changes without storing
/// file bytes.
#[test]
fn a_file_that_is_not_utf8_is_recorded_by_its_hash() {
    let root = Utf8TempDir::new().unwrap();
    fs::write(root.path().join("image.png"), [0x89, 0x50, 0xff, 0xfe]).unwrap();
    let mut review = Review::new("t".to_owned(), "Jane".to_owned(), at(), vec![
        "image.png".to_owned(),
    ]);
    let options = Options::default();
    let store = Store::new(root.path().join("store"));
    let tree = Tree::new(root.path(), &options, store.dir());
    let blobs = store.blobs(id());

    assert_eq!(tree.record(&mut review, &blobs, at()), Ok(1));
    assert_eq!(
        review.versions[0].files,
        files([(
            "image.png",
            FileEntry::new(FileContent::Binary(hash_bytes(&[0x89, 0x50, 0xff, 0xfe])))
        )])
    );
    assert_eq!(review.blob(1, "image.png"), None);
    assert!(!root.path().join("store").exists());
    assert_eq!(tree.changed(&review), Ok(false));

    fs::write(root.path().join("image.png"), [0x89, 0x50, 0xff, 0xff]).unwrap();
    assert_eq!(tree.changed(&review), Ok(true));
    assert_eq!(tree.record(&mut review, &blobs, at()), Ok(2));
}

#[test]
fn a_file_matching_a_generated_pattern_is_marked() {
    let root = Utf8TempDir::new().unwrap();
    fs::create_dir_all(root.path().join("crates/a")).unwrap();
    fs::write(root.path().join("Cargo.lock"), "lock\n").unwrap();
    fs::write(root.path().join("crates/a/Cargo.lock"), "lock\n").unwrap();
    fs::write(root.path().join("crates/a/lib.rs"), "code\n").unwrap();
    let Value::Object(options) = json!({ "generated": ["**/Cargo.lock"] }) else {
        panic!("options are an object");
    };
    let options = Options::read(&options).unwrap();
    let mut review = Review::new("t".to_owned(), "Jane".to_owned(), at(), vec![
        "Cargo.lock".to_owned(),
        "crates/a/Cargo.lock".to_owned(),
        "crates/a/lib.rs".to_owned(),
    ]);
    let store = Store::new(root.path().join("store"));
    let blobs = store.blobs(id());

    Tree::new(root.path(), &options, store.dir())
        .record(&mut review, &blobs, at())
        .unwrap();

    let generated = FileEntry {
        generated: true,
        ..entry("lock\n")
    };
    assert_eq!(
        review.versions[0].files,
        files([
            ("Cargo.lock", generated.clone()),
            ("crates/a/Cargo.lock", generated),
            ("crates/a/lib.rs", entry("code\n")),
        ])
    );
}

/// Reading a removed checkout as a tree of missing files would record a version
/// in which every tracked file is deleted.
#[test]
fn the_working_tree_of_a_removed_root_is_refused() {
    let tmp = Utf8TempDir::new().unwrap();
    let removed = tmp.path().join("removed");

    assert_eq!(
        working_tree(&removed, &["docs/a.md".to_owned()]).unwrap_err(),
        "The checkout directory no longer exists."
    );
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_read_is_refused_by_its_tracked_path() {
    let root = Utf8TempDir::new().unwrap();
    fs::create_dir(root.path().join("docs")).unwrap();

    // Reading a directory as a file triggers a read error for the tracked path.
    assert_eq!(
        working_tree(root.path(), &["docs".to_owned()]).unwrap_err(),
        "Cannot read docs: Is a directory (os error 21)"
    );
}

#[test]
fn a_base_program_that_cannot_run_is_an_error() {
    let root = Utf8TempDir::new().unwrap();
    let command = ["jp-review-test-no-such-program".to_owned()];

    let error = base(root.path(), &command, &["a.md".to_owned()]).unwrap_err();

    assert!(
        error.starts_with("The `base` command, `jp-review-test-no-such-program`, couldn't run: "),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn the_base_is_what_the_command_prints_for_each_path() {
    let root = Utf8TempDir::new().unwrap();
    fs::write(root.path().join("a.md"), "one\n").unwrap();
    let command = ["cat".to_owned(), "./{path}".to_owned()];

    let contents = base(root.path(), &command, &[
        "a.md".to_owned(),
        "new.md".to_owned(),
    ])
    .unwrap();

    // `cat` exits non-zero for the file it can't find, which has no base.
    assert_eq!(
        contents,
        Contents::from([
            ("a.md".to_owned(), text("one\n")),
            ("new.md".to_owned(), Side::Absent),
        ])
    );
}

#[test]
fn a_comparison_is_recorded_as_its_base_and_a_version_comparing_against_it() {
    let mut compared = ComparisonFixture::new();

    let version = compared.record(vec![
        change("a.rs", text("one\n"), text("ONE\n")),
        change("gone.rs", text("gone\n"), Side::Absent),
        change("new.rs", Side::Absent, text("new\n")),
    ]);

    assert_eq!(version, 2);
    assert_eq!(compared.review.versions, vec![
        Version {
            number: 1,
            label: Some("base".to_owned()),
            created_at: at(),
            base: None,
            files: files([
                ("a.rs", entry("one\n")),
                ("gone.rs", entry("gone\n")),
                ("new.rs", None.into()),
            ]),
        },
        Version {
            number: 2,
            label: None,
            created_at: at(),
            base: Some(1),
            files: files([
                ("a.rs", entry("ONE\n")),
                ("gone.rs", None.into()),
                ("new.rs", entry("new\n")),
            ]),
        },
    ]);
    assert_eq!(compared.review.base(), Some(1));
    assert_eq!(compared.blobs.get(&hash("one\n")).unwrap(), "one\n");
    assert_eq!(compared.blobs.get(&hash("ONE\n")).unwrap(), "ONE\n");
}

#[test]
fn a_comparison_that_finds_the_same_changes_records_nothing() {
    let mut compared = ComparisonFixture::new();
    compared.record(vec![change("a.rs", text("one\n"), text("ONE\n"))]);

    assert!(!compared.differs(vec![change("a.rs", text("one\n"), text("ONE\n"))]));
    let version = compared.record(vec![change("a.rs", text("one\n"), text("ONE\n"))]);

    assert_eq!(version, 2);
    assert_eq!(compared.review.versions.len(), 2);
    assert!(compared.differs(vec![change("a.rs", text("one\n"), text("Won\n"))]));
}

/// Extending the base version with a newly differing file lets earlier
/// working-tree versions resolve its base content.
#[test]
fn a_file_that_starts_to_differ_joins_with_what_the_base_holds_of_it() {
    let mut compared = ComparisonFixture::new();
    compared.record(vec![change("a.rs", text("one\n"), text("ONE\n"))]);

    let version = compared.record(vec![
        change("a.rs", text("one\n"), text("ONE\n")),
        change("b.rs", text("two\n"), text("TWO\n")),
    ]);

    assert_eq!(version, 3);
    let versions = &compared.review.versions;
    assert_eq!(versions.len(), 3);
    assert_eq!(
        versions[0].files,
        files([("a.rs", entry("one\n")), ("b.rs", entry("two\n"))])
    );
    assert_eq!(versions[1].files, files([("a.rs", entry("ONE\n"))]));
    assert_eq!(versions[2].base, Some(1));
    assert_eq!(
        versions[2].files,
        files([("a.rs", entry("ONE\n")), ("b.rs", entry("TWO\n"))])
    );
    assert_eq!(compared.review.files(2), ["a.rs"]);
    assert_eq!(
        compared.review.blob(2, "b.rs"),
        Some(hash("two\n").as_str())
    );
}

#[test]
fn a_file_that_stops_differing_leaves() {
    let mut compared = ComparisonFixture::new();
    compared.record(vec![
        change("a.rs", text("one\n"), text("ONE\n")),
        change("b.rs", text("two\n"), text("TWO\n")),
    ]);
    fs::write(compared.root.path().join("b.rs"), "two\n").unwrap();

    let version = compared.record(vec![change("a.rs", text("one\n"), text("ONE\n"))]);

    assert_eq!(version, 3);
    let latest = compared.review.latest().unwrap();
    assert_eq!(latest.base, Some(1));
    assert_eq!(latest.files, files([("a.rs", entry("ONE\n"))]));
    assert_eq!(compared.review.versions.len(), 3);
    // It holds what the base does, which the version reads there.
    assert_eq!(
        compared.review.blob(3, "b.rs"),
        Some(hash("two\n").as_str())
    );
}

#[test]
fn a_file_that_stops_differing_stays_while_a_comment_on_it_is_open() {
    let mut compared = ComparisonFixture::new();
    compared.record(vec![
        change("a.rs", text("one\n"), text("ONE\n")),
        change("b.rs", text("two\n"), text("TWO\n")),
    ]);
    let comment = compared.comment(2, Target::File("b.rs".to_owned()));
    fs::write(compared.root.path().join("b.rs"), "two\n").unwrap();

    compared.record(vec![change("a.rs", text("one\n"), text("ONE\n"))]);

    assert_eq!(
        compared.review.latest().unwrap().files,
        files([("a.rs", entry("ONE\n")), ("b.rs", entry("two\n"))])
    );

    compared.review.resolve(comment, at()).unwrap();
    let version = compared.record(vec![change("a.rs", text("one\n"), text("ONE\n"))]);

    assert_eq!(version, 4);
    assert_eq!(
        compared.review.latest().unwrap().files,
        files([("a.rs", entry("ONE\n"))])
    );
}

/// Merging the base branch into the one under review changes what the files are
/// compared with.
#[test]
fn a_base_that_moved_is_recorded_as_a_new_base_version() {
    let mut compared = ComparisonFixture::new();
    compared.record(vec![change("a.rs", text("one\ntwo\n"), text("one\nTWO\n"))]);

    let version = compared.record(vec![change(
        "a.rs",
        text("zero\none\ntwo\n"),
        text("zero\none\nTWO\n"),
    )]);

    assert_eq!(version, 4);
    assert_eq!(compared.review.versions[2..], [
        Version {
            number: 3,
            label: Some("base".to_owned()),
            created_at: at(),
            base: None,
            files: files([("a.rs", entry("zero\none\ntwo\n"))]),
        },
        Version {
            number: 4,
            label: None,
            created_at: at(),
            base: Some(3),
            files: files([("a.rs", entry("zero\none\nTWO\n"))]),
        },
    ]);
    assert_eq!(compared.review.base(), Some(3));
    assert_eq!(compared.review.versions[1].base, Some(1));
}

/// A file that stopped differing matches the base, so a changed working-tree
/// copy means the base moved and must be recorded as a new base version.
#[test]
fn moving_base_is_recorded_even_for_file_that_left_comparison() {
    let mut compared = ComparisonFixture::new();
    compared.record(vec![
        change("a.rs", text("one\n"), text("ONE\n")),
        change("b.rs", text("two\n"), text("TWO\n")),
    ]);
    // Base absorbed the branch edit to `b.rs`, so `b.rs` no longer differs.
    fs::write(compared.root.path().join("b.rs"), "TWO\n").unwrap();

    let version = compared.record(vec![change("a.rs", text("one\n"), text("ONE\n"))]);

    assert_eq!(version, 4);
    assert_eq!(
        compared.review.versions[2].files,
        files([("a.rs", entry("one\n")), ("b.rs", entry("TWO\n"))])
    );
    assert_eq!(
        compared.review.versions[3].files,
        files([("a.rs", entry("ONE\n"))])
    );
    assert_eq!(
        compared.review.blob(4, "b.rs"),
        Some(hash("TWO\n").as_str())
    );
}

/// Comments anchored on a base version project across base updates onto the
/// base version that the displayed version compares against.
#[test]
fn base_comment_projects_across_replaced_base_versions() {
    let mut compared = ComparisonFixture::new();
    compared.record(vec![change("a.rs", text("one\ntwo\n"), text("one\nTWO\n"))]);
    let comment = compared.comment(1, lines("a.rs", "2"));

    assert_eq!(
        compared.placed(comment, 2),
        Some(wire::Placed {
            version: 1,
            path: None,
            range: Some("2".to_owned()),
            bytes: Some([4, 7]),
        })
    );

    compared.record(vec![change(
        "a.rs",
        text("zero\none\ntwo\n"),
        text("zero\none\nTWO\n"),
    )]);

    assert_eq!(
        compared.placed(comment, 4),
        Some(wire::Placed {
            version: 3,
            path: None,
            range: Some("3".to_owned()),
            bytes: Some([9, 12]),
        })
    );
}

#[test]
fn a_renamed_file_keeps_its_comment_under_its_new_path() {
    let mut compared = ComparisonFixture::new();
    compared.record(vec![change(
        "old.rs",
        text("one\ntwo\n"),
        text("one\nTWO\n"),
    )]);
    let comment = compared.comment(2, lines("old.rs", "2"));

    let version = compared.record(vec![Change {
        renamed_from: Some("old.rs".to_owned()),
        ..change("new.rs", text("one\ntwo\n"), text("one\nTWO\n"))
    }]);

    assert_eq!(version, 3);
    let latest = compared.review.latest().unwrap();
    assert_eq!(latest.base, Some(1));
    assert_eq!(
        latest.files,
        files([("new.rs", FileEntry {
            from: Some("old.rs".to_owned()),
            ..entry("one\nTWO\n")
        })])
    );
    assert_eq!(
        compared.review.versions[0].files,
        files([("old.rs", entry("one\ntwo\n"))])
    );
    assert_eq!(
        compared.placed(comment, 3),
        Some(wire::Placed {
            version: 3,
            path: Some("new.rs".to_owned()),
            range: Some("2".to_owned()),
            bytes: Some([4, 7]),
        })
    );
}

#[test]
fn renamed_and_edited_file_keeps_comment_on_unchanged_lines() {
    let mut compared = ComparisonFixture::new();
    compared.record(vec![change(
        "old.rs",
        text("one\ntwo\n"),
        text("one\nTWO\n"),
    )]);
    let kept = compared.comment(2, lines("old.rs", "2"));
    let edited = compared.comment(2, lines("old.rs", "1"));

    compared.record(vec![Change {
        renamed_from: Some("old.rs".to_owned()),
        ..change("new.rs", text("one\ntwo\n"), text("zero\nWON\nTWO\n"))
    }]);

    assert_eq!(
        compared.placed(kept, 3),
        Some(wire::Placed {
            version: 3,
            path: Some("new.rs".to_owned()),
            range: Some("3".to_owned()),
            bytes: Some([9, 12]),
        })
    );
    assert_eq!(compared.placed(edited, 3), None);
}

/// Added files have no base path, so a rename during a pass is matched by
/// identical content.
#[test]
fn added_file_renamed_without_edits_keeps_comment() {
    let mut compared = ComparisonFixture::new();
    compared.record(vec![change("added.rs", Side::Absent, text("one\ntwo\n"))]);
    let comment = compared.comment(2, lines("added.rs", "1"));

    compared.record(vec![change("moved.rs", Side::Absent, text("one\ntwo\n"))]);

    assert_eq!(
        compared.review.latest().unwrap().files,
        files([("moved.rs", entry("one\ntwo\n"))])
    );
    assert_eq!(
        compared.placed(comment, 3),
        Some(wire::Placed {
            version: 3,
            path: Some("moved.rs".to_owned()),
            range: Some("1".to_owned()),
            bytes: Some([0, 3]),
        })
    );
}

/// When an added file is moved and edited, it cannot be matched to the old path
/// and is recorded as a deletion (kept while commented) plus a new addition.
#[test]
fn an_added_file_renamed_and_edited_is_a_deleted_file_and_an_added_one() {
    let mut compared = ComparisonFixture::new();
    compared.record(vec![change("added.rs", Side::Absent, text("one\ntwo\n"))]);
    let comment = compared.comment(2, lines("added.rs", "1"));

    compared.record(vec![change("moved.rs", Side::Absent, text("one\nTWO\n"))]);

    assert_eq!(
        compared.review.latest().unwrap().files,
        files([("added.rs", None.into()), ("moved.rs", entry("one\nTWO\n")),])
    );
    assert_eq!(compared.placed(comment, 3), None);
}

/// When multiple added files with identical content move simultaneously,
/// content matching is ambiguous, so each becomes a deletion and an addition.
#[test]
fn identical_added_files_moved_together_are_not_followed() {
    let mut compared = ComparisonFixture::new();
    compared.record(vec![
        change("a/mod.rs", Side::Absent, text("")),
        change("b/mod.rs", Side::Absent, text("")),
    ]);
    let first = compared.comment(2, Target::File("a/mod.rs".to_owned()));
    let second = compared.comment(2, Target::File("b/mod.rs".to_owned()));

    compared.record(vec![
        change("c/mod.rs", Side::Absent, text("")),
        change("d/mod.rs", Side::Absent, text("")),
    ]);

    assert_eq!(
        compared.review.latest().unwrap().files,
        files([
            ("a/mod.rs", None.into()),
            ("b/mod.rs", None.into()),
            ("c/mod.rs", entry("")),
            ("d/mod.rs", entry("")),
        ])
    );
    assert_eq!(compared.placed(first, 3), None);
    assert_eq!(compared.placed(second, 3), None);
    assert_eq!(
        compared.diff(2, 3),
        "--- v2/a/mod.rs\n+++ /dev/null\n--- v2/b/mod.rs\n+++ /dev/null\n--- /dev/null\n+++ \
         v3/c/mod.rs\n--- /dev/null\n+++ v3/d/mod.rs\n"
    );
}

/// When a new file occupies a rename source path, the base version keeps the
/// content of the renamed file and the new file diffs as added.
#[test]
fn new_file_at_rename_source_path_is_recorded_as_added() {
    let mut compared = ComparisonFixture::new();

    compared.record(vec![
        Change {
            renamed_from: Some("z.md".to_owned()),
            ..change("a.md", text("old\n"), text("old\n"))
        },
        change("z.md", Side::Absent, text("new\n")),
    ]);

    assert_eq!(
        compared.review.versions[0].files,
        files([("z.md", entry("old\n"))])
    );
    assert_eq!(
        compared.diff(1, 2),
        "--- v1/z.md\n+++ v2/a.md\n--- /dev/null\n+++ v2/z.md\n@@ -0,0 +1 @@\n+new\n"
    );
}

/// Comparison changes are sorted by path, so a new file at a rename source path
/// can appear before the rename entry.
#[test]
fn new_file_before_rename_entry_is_recorded_as_added() {
    let mut compared = ComparisonFixture::new();

    compared.record(vec![change("a.md", Side::Absent, text("new\n")), Change {
        renamed_from: Some("a.md".to_owned()),
        ..change("z.md", text("old\n"), text("old\n"))
    }]);

    assert_eq!(
        compared.review.versions[0].files,
        files([("a.md", entry("old\n"))])
    );
    assert_eq!(
        compared.diff(1, 2),
        "--- /dev/null\n+++ v2/a.md\n@@ -0,0 +1 @@\n+new\n--- v1/a.md\n+++ v2/z.md\n"
    );
}

/// A new base version retains files that already left the change set so
/// comments anchored on their base lines stay placed.
#[test]
fn a_replaced_base_keeps_the_files_that_left_the_change_set() {
    let mut compared = ComparisonFixture::new();
    compared.record(vec![
        change("a.rs", text("one\n"), text("ONE\n")),
        change("b.rs", text("two\n"), text("TWO\n")),
    ]);
    let comment = compared.comment(1, lines("a.rs", "1"));
    compared.review.resolve(comment, at()).unwrap();
    fs::write(compared.root.path().join("a.rs"), "one\n").unwrap();
    compared.record(vec![change("b.rs", text("two\n"), text("TWO\n"))]);

    let version = compared.record(vec![change(
        "b.rs",
        text("zero\ntwo\n"),
        text("zero\nTWO\n"),
    )]);

    assert_eq!(version, 5);
    assert_eq!(
        compared.review.versions[3].files,
        files([("a.rs", entry("one\n")), ("b.rs", entry("zero\ntwo\n")),])
    );
    assert_eq!(
        compared.placed(comment, 5),
        Some(wire::Placed {
            version: 4,
            path: None,
            range: Some("1".to_owned()),
            bytes: Some([0, 3]),
        })
    );
}

/// Binary files store the diff-reported hash in the base version and the
/// on-disk SHA-256 in working-tree versions.
#[test]
fn a_binary_file_of_a_comparison_is_recorded_by_its_hashes() {
    let mut compared = ComparisonFixture::new();
    let logo = |after: &str| {
        change(
            "logo.png",
            Side::Binary("1b2c3d4".to_owned()),
            Side::Binary(after.to_owned()),
        )
    };

    compared.record(vec![logo("aaaa")]);

    let binary = |hash: &str| FileEntry::new(FileContent::Binary(hash.to_owned()));
    assert_eq!(
        compared.review.versions[0].files,
        files([("logo.png", binary("1b2c3d4"))])
    );
    assert_eq!(
        compared.review.versions[1].files,
        files([("logo.png", binary("aaaa"))])
    );
    assert!(!compared.differs(vec![logo("aaaa")]));
    assert_eq!(compared.record(vec![logo("bbbb")]), 3);
    assert_eq!(compared.review.versions[2].base, Some(1));
}
