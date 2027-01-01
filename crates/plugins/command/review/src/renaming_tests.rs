use std::fs;

use camino::Utf8PathBuf;
use camino_tempfile::Utf8TempDir;
use jp_plugin::message::OutputFormat;
use pretty_assertions::assert_eq;
use serde_json::{Value, json};

use super::*;
use crate::{cmd, options::Options, store::Store};

/// What `docs/old.md` holds when a test starts.
const BEFORE: &str = "# Title\n\nFirst line.\n";

/// What the file holds once it moved, in the tests that change it too.
const AFTER: &str = "# A new title\n\nFirst line.\n";

/// A workspace holding `docs/old.md` and `docs/other.md`, with what a command
/// run in it reads of the configuration.
struct Workspace {
    tmp: Utf8TempDir,
    config: Value,
    options: Options,
}

impl Workspace {
    fn new() -> Self {
        let tmp = Utf8TempDir::new().unwrap();
        fs::create_dir_all(tmp.path().join("docs")).unwrap();
        fs::write(tmp.path().join("docs/old.md"), BEFORE).unwrap();
        fs::write(tmp.path().join("docs/other.md"), "Other.\n").unwrap();

        Self {
            tmp,
            config: json!({ "user": { "name": "Jane Doe <jane@example.com>" } }),
            options: Options::default(),
        }
    }

    fn root(&self) -> Utf8PathBuf {
        self.tmp.path().to_path_buf()
    }

    /// A command run from `cwd`, a directory relative to the workspace root,
    /// printing text.
    fn ctx_in(&self, cwd: &str) -> Context<'_> {
        Context {
            root: self.root(),
            root_key: "3fa9c1d27b604e18".to_owned(),
            cwd: self.root().join(cwd),
            config: &self.config,
            options: &self.options,
            store: Store::new(self.root().join(".user/review")),
            format: OutputFormat::Text,
        }
    }

    fn ctx(&self) -> Context<'_> {
        self.ctx_in("")
    }

    /// Start a review of both files, returning its id.
    fn review(&self) -> ReviewId {
        let paths = vec!["docs/old.md".to_owned(), "docs/other.md".to_owned()];

        cmd::create(&self.ctx(), paths, None, None, None).unwrap().0
    }

    /// Move `docs/old.md` to `docs/new.md`, which then holds `text`.
    fn move_file(&self, text: &str) {
        fs::remove_file(self.root().join("docs/old.md")).unwrap();
        fs::write(self.root().join("docs/new.md"), text).unwrap();
    }
}

#[test]
fn a_moved_file_is_renamed_and_recorded_as_the_next_version() {
    let workspace = Workspace::new();
    let id = workspace.review();
    workspace.move_file(AFTER);
    let ctx = workspace.ctx();

    let output = rename(&ctx, id, "docs/old.md", "docs/new.md").unwrap();

    assert_eq!(
        output.text,
        format!("Renamed docs/old.md to docs/new.md in {id}, as version 2.\n")
    );
    let review = ctx.store.read(id).unwrap();
    let blobs = ctx.store.blobs(id);
    let held = |version| {
        blobs
            .get(review.blob(version, "docs/new.md").unwrap())
            .unwrap()
    };
    assert_eq!(review.paths, ["docs/new.md", "docs/other.md"]);
    assert_eq!(held(1), BEFORE);
    assert_eq!(held(2), AFTER);
    assert_eq!(
        review
            .renames
            .iter()
            .map(|rename| {
                (
                    rename.from.as_str(),
                    rename.to.as_str(),
                    rename.version,
                    rename.role,
                    rename.author.as_str(),
                )
            })
            .collect::<Vec<_>>(),
        [(
            "docs/old.md",
            "docs/new.md",
            2,
            Role::Reviewer,
            "Jane Doe <jane@example.com>"
        )]
    );
}

/// The version is what a later pass counts the rename from, so one is recorded
/// for a file that moved as it was.
#[test]
fn a_file_moved_as_it_was_still_gets_a_version() {
    let workspace = Workspace::new();
    let id = workspace.review();
    workspace.move_file(BEFORE);
    let ctx = workspace.ctx();

    let output = rename(&ctx, id, "docs/old.md", "docs/new.md").unwrap();

    assert_eq!(
        output.text,
        format!("Renamed docs/old.md to docs/new.md in {id}, as version 2.\n")
    );
    let review = ctx.store.read(id).unwrap();
    assert_eq!(
        review.version(2).unwrap().files,
        review.version(1).unwrap().files
    );
}

#[test]
fn paths_are_read_from_the_current_directory_first() {
    let workspace = Workspace::new();
    let id = workspace.review();
    workspace.move_file(AFTER);
    let ctx = workspace.ctx_in("docs");

    let output = rename(&ctx, id, "old.md", "./new.md").unwrap();

    assert_eq!(
        output.text,
        format!("Renamed docs/old.md to docs/new.md in {id}, as version 2.\n")
    );
}

/// A file copied to another path didn't move, and the review goes on tracking
/// the one it has.
#[test]
fn a_rename_is_refused_while_the_old_path_still_holds_a_file() {
    let workspace = Workspace::new();
    let id = workspace.review();
    fs::write(workspace.root().join("docs/new.md"), AFTER).unwrap();
    let ctx = workspace.ctx();
    let before = ctx.store.read(id).unwrap();

    let refused = rename(&ctx, id, "docs/old.md", "docs/new.md").unwrap_err();

    assert_eq!(
        refused,
        "`docs/old.md` is still in the working tree. A rename records a move already made: move \
         the file first, or name the tracked file that moved."
    );
    assert_eq!(ctx.store.read(id).unwrap(), before);
}

#[test]
fn a_rename_needs_a_file_in_the_workspace_to_rename_to() {
    let workspace = Workspace::new();
    let id = workspace.review();
    fs::remove_file(workspace.root().join("docs/old.md")).unwrap();
    let ctx = workspace.ctx();
    let before = ctx.store.read(id).unwrap();

    assert_eq!(
        rename(&ctx, id, "docs/old.md", "docs/new.md").unwrap_err(),
        "No file at docs/new.md."
    );
    assert_eq!(
        rename(&ctx, id, "docs/old.md", "../elsewhere.md").unwrap_err(),
        "../elsewhere.md is outside the workspace."
    );
    assert_eq!(ctx.store.read(id).unwrap(), before);
}

#[test]
fn only_a_file_the_review_tracks_is_renamed_and_only_to_one_it_doesnt() {
    let workspace = Workspace::new();
    let id = workspace.review();
    workspace.move_file(AFTER);
    let ctx = workspace.ctx();
    let before = ctx.store.read(id).unwrap();

    assert_eq!(
        rename(&ctx, id, "docs/never.md", "docs/new.md").unwrap_err(),
        format!("`docs/never.md` is not a file in {id}, which tracks docs/old.md, docs/other.md.")
    );
    assert_eq!(
        rename(&ctx, id, "docs/old.md", "docs/other.md").unwrap_err(),
        format!("{id} tracks `docs/other.md` already.")
    );
    assert_eq!(ctx.store.read(id).unwrap(), before);
}

/// A version holds a file's text, so the file renamed to has to be text.
#[test]
fn a_rename_to_a_file_that_isnt_text_is_refused() {
    let workspace = Workspace::new();
    let id = workspace.review();
    fs::remove_file(workspace.root().join("docs/old.md")).unwrap();
    fs::write(workspace.root().join("docs/new.md"), [0xff, 0xfe]).unwrap();
    let ctx = workspace.ctx();
    let before = ctx.store.read(id).unwrap();

    let refused = rename(&ctx, id, "docs/old.md", "docs/new.md").unwrap_err();

    assert_eq!(
        refused,
        format!(
            "{} is not UTF-8 text, which a review can't comment on.",
            workspace.root().join("docs/new.md")
        )
    );
    assert_eq!(ctx.store.read(id).unwrap(), before);
}

#[test]
fn a_tracked_file_the_working_tree_lost_is_pointed_out_with_the_command() {
    let workspace = Workspace::new();
    let id = workspace.review();
    let ctx = workspace.ctx();
    let review = ctx.store.read(id).unwrap();
    assert_eq!(missing_notes(&ctx.root, id, &review), Vec::<String>::new());

    workspace.move_file(AFTER);

    assert_eq!(missing_notes(&ctx.root, id, &review), [format!(
        "docs/old.md is gone from the working tree. If it moved, record where with `jp review \
         rename {id} docs/old.md <NEW-PATH>`."
    )]);
}

/// A closed review takes no rename, so it isn't told to record one.
#[test]
fn a_closed_review_is_not_told_of_a_lost_file() {
    let workspace = Workspace::new();
    let id = workspace.review();
    workspace.move_file(AFTER);
    let ctx = workspace.ctx();
    cmd::close(&ctx, id).unwrap();
    let review = ctx.store.read(id).unwrap();

    assert_eq!(missing_notes(&ctx.root, id, &review), Vec::<String>::new());
    assert_eq!(
        rename(&ctx, id, "docs/old.md", "docs/new.md").unwrap_err(),
        format!("{id} is closed.")
    );
}
