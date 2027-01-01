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

/// The entry of a text file holding `content`.
fn entry(content: &str) -> FileEntry {
    Some(hash(content)).into()
}

fn files<const N: usize>(entries: [(&str, FileEntry); N]) -> Files {
    entries
        .into_iter()
        .map(|(path, entry)| (path.to_owned(), entry))
        .collect()
}

/// A file at `path` that differs from the base: `before` there, `after` now.
fn change(path: &str, before: Side, after: Side) -> Change {
    Change {
        path: path.to_owned(),
        renamed_from: None,
        before,
        after,
    }
}

/// A comparison that finds the changes a test gives it.
struct Fixed(Vec<Change>);

impl Compare for Fixed {
    fn changes(&self, _root: &Utf8Path) -> Result<Vec<Change>, String> {
        Ok(self.0.clone())
    }
}

/// A review of a comparison, with the workspace and the blobs it records.
struct Compared {
    root: Utf8TempDir,
    blobs: Blobs,
    review: Review,
}

impl Compared {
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
        let tree = Tree::new(self.root.path(), &options);

        tree.compared(&self.review, &Fixed(changes))
            .unwrap()
            .store(&mut self.review, &self.blobs, at())
            .unwrap()
    }

    /// Whether recording the working tree would add anything while the
    /// comparison finds `changes`.
    fn differs(&self, changes: Vec<Change>) -> bool {
        let options = Options::default();
        let tree = Tree::new(self.root.path(), &options);

        tree.compared(&self.review, &Fixed(changes))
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
    let tree = Tree::new(root.path(), &options);
    assert_eq!(tree.changed(&review), Ok(true));

    let blobs = Store::new(root.path().join("store")).blobs(id());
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

/// A file that isn't text is followed by its hash: a version says when it
/// changed, and stores nothing of it.
#[test]
fn a_file_that_is_not_utf8_is_recorded_by_its_hash() {
    let root = Utf8TempDir::new().unwrap();
    fs::write(root.path().join("image.png"), [0x89, 0x50, 0xff, 0xfe]).unwrap();
    let mut review = Review::new("t".to_owned(), "Jane".to_owned(), at(), vec![
        "image.png".to_owned(),
    ]);
    let options = Options::default();
    let tree = Tree::new(root.path(), &options);
    let blobs = Store::new(root.path().join("store")).blobs(id());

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
    let blobs = Store::new(root.path().join("store")).blobs(id());

    Tree::new(root.path(), &options)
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
    let mut compared = Compared::new();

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
    let mut compared = Compared::new();
    compared.record(vec![change("a.rs", text("one\n"), text("ONE\n"))]);

    assert!(!compared.differs(vec![change("a.rs", text("one\n"), text("ONE\n"))]));
    let version = compared.record(vec![change("a.rs", text("one\n"), text("ONE\n"))]);

    assert_eq!(version, 2);
    assert_eq!(compared.review.versions.len(), 2);
    assert!(compared.differs(vec![change("a.rs", text("one\n"), text("Won\n"))]));
}

/// The base version gains the file, so a version recorded before the file
/// differed reads what the base holds of it.
#[test]
fn a_file_that_starts_to_differ_joins_with_what_the_base_holds_of_it() {
    let mut compared = Compared::new();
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
    let mut compared = Compared::new();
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
    let mut compared = Compared::new();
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
    let mut compared = Compared::new();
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

/// A file that left the comparison holds what the base does, so a base version
/// that recorded something else for it is out of date.
#[test]
fn a_base_that_moved_under_a_file_that_left_is_recorded_too() {
    let mut compared = Compared::new();
    compared.record(vec![
        change("a.rs", text("one\n"), text("ONE\n")),
        change("b.rs", text("two\n"), text("TWO\n")),
    ]);
    // The base took the branch's change to `b.rs`, which no longer differs.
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

/// A comment on a line of the base is placed in the base version the shown
/// version compares against, and carries there as a comment carries between
/// versions.
#[test]
fn a_comment_on_the_base_carries_to_the_base_that_replaces_it() {
    let mut compared = Compared::new();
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
    let mut compared = Compared::new();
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
fn a_file_renamed_and_edited_keeps_its_comment_on_the_lines_left_alone() {
    let mut compared = Compared::new();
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

/// A file the branch added has no path in the base to know it by, so a pass
/// that moves it is followed by its content.
#[test]
fn an_added_file_a_pass_renames_keeps_its_comment_when_its_content_is_unchanged() {
    let mut compared = Compared::new();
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

/// With other content at another path, nothing says the two are one file: the
/// first was deleted, and stays listed while its comment is open.
#[test]
fn an_added_file_renamed_and_edited_is_a_deleted_file_and_an_added_one() {
    let mut compared = Compared::new();
    compared.record(vec![change("added.rs", Side::Absent, text("one\ntwo\n"))]);
    let comment = compared.comment(2, lines("added.rs", "1"));

    compared.record(vec![change("moved.rs", Side::Absent, text("one\nTWO\n"))]);

    assert_eq!(
        compared.review.latest().unwrap().files,
        files([("added.rs", None.into()), ("moved.rs", entry("one\nTWO\n")),])
    );
    assert_eq!(compared.placed(comment, 3), None);
}

/// The comparison names what the base holds of a binary file by a hash of its
/// own, and the working tree's by the hash of what the file holds.
#[test]
fn a_binary_file_of_a_comparison_is_recorded_by_its_hashes() {
    let mut compared = Compared::new();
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
