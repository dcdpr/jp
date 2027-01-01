use std::fs;

use camino::Utf8PathBuf;
use camino_tempfile::Utf8TempDir;
use jp_plugin::message::OutputFormat;
use pretty_assertions::assert_eq;
use serde_json::{Value, json};

use super::*;
use crate::{
    checkout::{Checkouts, NoHostRoots, StoreScope},
    cmd::{self, Subject},
    model::{FileContent, FileEntry},
    options::Options,
    store::{Store, hash_bytes},
    tests::test_support::{ROOT_KEY, live_checkout},
};

const BEFORE: &str = "# Title\n\nFirst line.\n";
const AFTER: &str = "# A new title\n\nFirst line.\n";

/// A workspace of one checkout, its reviews stored inside the checkout.
struct Workspace {
    tmp: Utf8TempDir,
    config: Value,
    options: Options,
    checkouts: Checkouts<'static>,
}

impl Workspace {
    fn new() -> Self {
        let tmp = Utf8TempDir::new().unwrap();
        fs::create_dir_all(tmp.path().join("docs")).unwrap();
        fs::write(tmp.path().join("docs/old.md"), BEFORE).unwrap();
        fs::write(tmp.path().join("docs/other.md"), "Other.\n").unwrap();

        Self {
            checkouts: Checkouts::new(
                live_checkout(ROOT_KEY, tmp.path()),
                StoreScope::CheckoutLocal,
                Box::new(NoHostRoots),
            ),
            tmp,
            config: json!({ "user": { "name": "Jane Doe <jane@example.com>" } }),
            options: Options::default(),
        }
    }

    fn root(&self) -> Utf8PathBuf {
        self.tmp.path().to_path_buf()
    }

    fn ctx_in(&self, cwd: &str) -> Context<'_> {
        Context {
            root: self.root(),
            cwd: self.root().join(cwd),
            config: &self.config,
            options: &self.options,
            store: Store::new(self.root().join(".user/review")),
            checkouts: &self.checkouts,
            format: OutputFormat::Text,
        }
    }

    fn ctx(&self) -> Context<'_> {
        self.ctx_in("")
    }

    fn review(&self) -> ReviewId {
        let paths = ["docs/old.md".to_owned(), "docs/other.md".to_owned()];

        start_review(&self.ctx(), &paths)
    }

    fn move_file(&self, text: &str) {
        fs::remove_file(self.root().join("docs/old.md")).unwrap();
        fs::write(self.root().join("docs/new.md"), text).unwrap();
    }
}

fn start_review(ctx: &Context<'_>, paths: &[String]) -> ReviewId {
    let subject = Subject::Files { paths, base: None };

    cmd::create(ctx, ctx.checkouts.here(), subject, None, None)
        .unwrap()
        .0
}

#[test]
fn rename_updates_tracked_path_and_records_new_version() {
    let workspace = Workspace::new();
    let id = workspace.review();
    workspace.move_file(AFTER);
    let ctx = workspace.ctx();

    let output = rename(&ctx, id, "docs/old.md", "docs/new.md").unwrap();

    assert_eq!(
        output.text,
        format!("Renamed docs/old.md to docs/new.md in {id} (version 2).\n")
    );
    let review = ctx.store.read(id).unwrap();
    let blobs = ctx.store.blobs(id);
    let blob_at = |version| {
        blobs
            .get(review.blob(version, "docs/new.md").unwrap())
            .unwrap()
    };
    assert_eq!(review.paths, ["docs/new.md", "docs/other.md"]);
    assert_eq!(blob_at(1), BEFORE);
    assert_eq!(blob_at(2), AFTER);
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

/// Later passes report renames by version range, so an unchanged move still
/// creates a version.
#[test]
fn rename_records_version_even_when_contents_unchanged() {
    let workspace = Workspace::new();
    let id = workspace.review();
    workspace.move_file(BEFORE);
    let ctx = workspace.ctx();

    let output = rename(&ctx, id, "docs/old.md", "docs/new.md").unwrap();

    assert_eq!(
        output.text,
        format!("Renamed docs/old.md to docs/new.md in {id} (version 2).\n")
    );
    let review = ctx.store.read(id).unwrap();
    assert_eq!(
        review.version(2).unwrap().files,
        review.version(1).unwrap().files
    );
}

#[test]
fn rename_resolves_paths_relative_to_cwd_first() {
    let workspace = Workspace::new();
    let id = workspace.review();
    workspace.move_file(AFTER);
    let ctx = workspace.ctx_in("docs");

    let output = rename(&ctx, id, "old.md", "./new.md").unwrap();

    assert_eq!(
        output.text,
        format!("Renamed docs/old.md to docs/new.md in {id} (version 2).\n")
    );
}

#[test]
fn rename_fails_when_source_path_still_exists() {
    let workspace = Workspace::new();
    let id = workspace.review();
    fs::write(workspace.root().join("docs/new.md"), AFTER).unwrap();
    let ctx = workspace.ctx();
    let before = ctx.store.read(id).unwrap();

    let refused = rename(&ctx, id, "docs/old.md", "docs/new.md").unwrap_err();

    assert_eq!(
        refused,
        "`docs/old.md` still exists in the working tree. Recording a rename does not move files. \
         Move the file first, or pass the tracked path that moved."
    );
    assert_eq!(ctx.store.read(id).unwrap(), before);
}

#[test]
fn rename_fails_when_destination_missing_or_outside_workspace() {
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
fn rename_fails_for_untracked_source_or_tracked_destination() {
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
        format!("{id} already tracks `docs/other.md`.")
    );
    assert_eq!(ctx.store.read(id).unwrap(), before);
}

#[test]
fn rename_records_non_utf8_destination_by_its_hash() {
    let workspace = Workspace::new();
    let id = workspace.review();
    fs::remove_file(workspace.root().join("docs/old.md")).unwrap();
    fs::write(workspace.root().join("docs/new.md"), [0xff, 0xfe]).unwrap();
    let ctx = workspace.ctx();

    let output = rename(&ctx, id, "docs/old.md", "docs/new.md").unwrap();

    assert_eq!(
        output.text,
        format!("Renamed docs/old.md to docs/new.md in {id} (version 2).\n")
    );
    let review = ctx.store.read(id).unwrap();
    assert_eq!(review.paths, ["docs/new.md", "docs/other.md"]);
    assert_eq!(
        review.entry(2, "docs/new.md"),
        Some(&FileEntry::new(FileContent::Binary(hash_bytes(&[
            0xff, 0xfe
        ]))))
    );
    assert_eq!(
        review
            .blob(1, "docs/new.md")
            .map(|name| ctx.store.blobs(id).get(name)),
        Some(Ok(BEFORE.to_owned()))
    );
}

#[test]
fn missing_file_warnings_suggests_rename_command() {
    let workspace = Workspace::new();
    let id = workspace.review();
    let ctx = workspace.ctx();
    let review = ctx.store.read(id).unwrap();
    assert_eq!(
        missing_file_warnings(&ctx.root, id, &review),
        Vec::<String>::new()
    );

    workspace.move_file(AFTER);

    assert_eq!(missing_file_warnings(&ctx.root, id, &review), [format!(
        "docs/old.md is missing from the working tree. If it moved, record the new path with `jp \
         review rename {id} docs/old.md <NEW-PATH>`."
    )]);
}

/// The suggested command is pasted into a shell, where an unquoted space splits
/// the path into two arguments.
#[test]
fn missing_file_warning_quotes_path_for_the_shell() {
    let workspace = Workspace::new();
    let root = workspace.root();
    fs::write(root.join("docs/Release notes.md"), BEFORE).unwrap();
    let ctx = workspace.ctx();
    let id = start_review(&ctx, &["docs/Release notes.md".to_owned()]);
    let review = ctx.store.read(id).unwrap();

    fs::remove_file(root.join("docs/Release notes.md")).unwrap();

    assert_eq!(missing_file_warnings(&ctx.root, id, &review), [format!(
        "docs/Release notes.md is missing from the working tree. If it moved, record the new path \
         with `jp review rename {id} 'docs/Release notes.md' <NEW-PATH>`."
    )]);
}

/// Moving a file into a directory with the same name (for example, `docs/notes`
/// to `docs/notes/README.md`) still counts the original file as missing and
/// allows recording the rename.
#[test]
fn rename_succeeds_when_directory_replaces_source_file() {
    let workspace = Workspace::new();
    let root = workspace.root();
    fs::write(root.join("docs/notes"), BEFORE).unwrap();
    let ctx = workspace.ctx();
    let id = start_review(&ctx, &["docs/notes".to_owned()]);
    let review = ctx.store.read(id).unwrap();

    fs::remove_file(root.join("docs/notes")).unwrap();
    fs::create_dir(root.join("docs/notes")).unwrap();
    fs::write(root.join("docs/notes/README.md"), BEFORE).unwrap();

    assert_eq!(missing_file_warnings(&ctx.root, id, &review), [format!(
        "docs/notes is missing from the working tree. If it moved, record the new path with `jp \
         review rename {id} docs/notes <NEW-PATH>`."
    )]);
    let output = rename(&ctx, id, "docs/notes", "docs/notes/README.md").unwrap();
    assert_eq!(
        output.text,
        format!("Renamed docs/notes to docs/notes/README.md in {id} (version 2).\n")
    );
    assert_eq!(ctx.store.read(id).unwrap().paths, ["docs/notes/README.md"]);
}

#[test]
fn closed_review_emits_no_missing_file_warnings_and_rejects_rename() {
    let workspace = Workspace::new();
    let id = workspace.review();
    workspace.move_file(AFTER);
    let ctx = workspace.ctx();
    cmd::close(&ctx, id).unwrap();
    let review = ctx.store.read(id).unwrap();

    assert_eq!(
        missing_file_warnings(&ctx.root, id, &review),
        Vec::<String>::new()
    );
    assert_eq!(
        rename(&ctx, id, "docs/old.md", "docs/new.md").unwrap_err(),
        format!("{id} is closed.")
    );
}
