use super::*;

impl ChangedFile for &str {
    fn path(&self) -> &str {
        self
    }
}

fn set(paths: &[&str]) -> HashSet<String> {
    paths.iter().map(|path| (*path).to_owned()).collect()
}

const CHANGED: &[&str] = &[
    "Cargo.lock",
    "crates/llm/src/lib.rs",
    "crates/llm/tests/fixtures/a/one.snap",
    "crates/llm/tests/fixtures/b/two.snap",
];

const GENERATED: &[&str] = &[
    "Cargo.lock",
    "crates/llm/tests/fixtures/a/one.snap",
    "crates/llm/tests/fixtures/b/two.snap",
];

fn unfolded(requested: &[&str]) -> HashSet<String> {
    let requested: Vec<String> = requested.iter().map(|path| (*path).to_owned()).collect();
    let mut generated = set(GENERATED);
    unfold_requested(&requested, CHANGED, &mut generated);

    set(GENERATED).difference(&generated).cloned().collect()
}

#[test]
fn nothing_requested_unfolds_nothing() {
    assert_eq!(unfolded(&[]), set(&[]));
}

#[test]
fn a_generated_file_named_outright_is_unfolded() {
    assert_eq!(unfolded(&["Cargo.lock"]), set(&["Cargo.lock"]));
}

#[test]
fn a_directory_of_generated_changes_is_unfolded() {
    assert_eq!(
        unfolded(&["crates/llm/tests/fixtures/"]),
        set(&[
            "crates/llm/tests/fixtures/a/one.snap",
            "crates/llm/tests/fixtures/b/two.snap",
        ])
    );
}

#[test]
fn a_directory_holding_other_changes_unfolds_nothing() {
    // `crates/llm` also holds `src/lib.rs`, so asking for it asks for the
    // crate's changes, not for its fixtures.
    assert_eq!(unfolded(&["crates/llm"]), set(&[]));
    assert_eq!(unfolded(&["."]), set(&[]));
}

#[test]
fn nested_requests_are_each_decided_against_the_full_set() {
    assert_eq!(
        unfolded(&["crates/llm/tests/fixtures/a", "./crates/llm/tests"]),
        set(&[
            "crates/llm/tests/fixtures/a/one.snap",
            "crates/llm/tests/fixtures/b/two.snap",
        ])
    );
}

#[test]
fn a_path_prefix_that_is_not_a_directory_covers_nothing() {
    assert_eq!(unfolded(&["crates/llm/tests/fix"]), set(&[]));
}

#[test]
fn a_glob_unfolds_nothing() {
    assert_eq!(unfolded(&["**/*.snap"]), set(&[]));
}

#[test]
fn common_dir_of_files_in_sibling_directories() {
    let files = ["a/b/c/one.snap", "a/b/d/two.snap"];
    let refs: Vec<&&str> = files.iter().collect();

    assert_eq!(common_dir(&refs), "a/b");
}

#[test]
fn common_dir_of_top_level_files_is_the_root() {
    let files = ["one.snap", "a/two.snap"];
    let refs: Vec<&&str> = files.iter().collect();

    assert_eq!(common_dir(&refs), "");
}
