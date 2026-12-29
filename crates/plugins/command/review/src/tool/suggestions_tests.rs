use std::fs;

use camino_tempfile::Utf8TempDir;
use pretty_assertions::assert_eq;

use super::*;

/// A workspace holding `docs/a.md`, with `text` in it.
fn holding(text: &str) -> Utf8TempDir {
    let root = Utf8TempDir::new().unwrap();
    fs::create_dir_all(root.path().join("docs")).unwrap();
    fs::write(root.path().join("docs/a.md"), text).unwrap();

    root
}

/// The new text of `docs/a.md`, with suggestion #1 applied to it.
fn spliced(text: &str) -> apply::Spliced {
    apply::Spliced {
        text: text.to_owned(),
        applied: vec![(1, 0..3)],
        overlapping: vec![],
    }
}

#[test]
fn a_file_holding_what_was_spliced_is_replaced() {
    let root = holding("one two");
    let mut outcomes = BTreeMap::new();

    let written = write_files(
        root.path(),
        BTreeMap::from([(
            "docs/a.md".to_owned(),
            ("one two".to_owned(), spliced("ONE two")),
        )]),
        &mut outcomes,
    );

    assert_eq!(written.len(), 1);
    assert_eq!(outcomes, BTreeMap::new());
    assert_eq!(
        fs::read_to_string(root.path().join("docs/a.md")).unwrap(),
        "ONE two"
    );
    assert_eq!(
        fs::read_dir(root.path().join("docs")).unwrap().count(),
        1,
        "no temporary file is left behind"
    );
}

/// An edit saved after the suggestions were spliced is kept: the file is left
/// as it is, and its suggestions fail.
#[test]
fn a_file_that_changed_since_is_left_alone() {
    let root = holding("one two, edited");
    let mut outcomes = BTreeMap::new();

    let written = write_files(
        root.path(),
        BTreeMap::from([(
            "docs/a.md".to_owned(),
            ("one two".to_owned(), spliced("ONE two")),
        )]),
        &mut outcomes,
    );

    assert_eq!(written.len(), 0);
    assert_eq!(
        outcomes,
        BTreeMap::from([(
            1,
            Err(
                "docs/a.md changed while the suggestions were applied; apply them again."
                    .to_owned()
            )
        )])
    );
    assert_eq!(
        fs::read_to_string(root.path().join("docs/a.md")).unwrap(),
        "one two, edited"
    );
}

/// Replacing a file keeps what makes it the file it was: its permissions, and
/// the symlink that names it.
#[cfg(unix)]
#[test]
fn a_replaced_file_keeps_its_permissions_and_symlink() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    let root = holding("one two");
    let file = root.path().join("docs/a.md");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    symlink("a.md", root.path().join("docs/link.md")).unwrap();
    let mut outcomes = BTreeMap::new();

    write_files(
        root.path(),
        BTreeMap::from([(
            "docs/link.md".to_owned(),
            ("one two".to_owned(), spliced("ONE two")),
        )]),
        &mut outcomes,
    );

    assert_eq!(outcomes, BTreeMap::new());
    assert_eq!(fs::read_to_string(&file).unwrap(), "ONE two");
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert!(
        fs::symlink_metadata(root.path().join("docs/link.md"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}
