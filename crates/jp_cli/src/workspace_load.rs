//! Workspace opening, store preparation, and checkout registration.
//!
//! [`load_workspace`] opens the [`Workspace`] at a bootstrap-selected root,
//! with [`LoadIntent`] controlling whether user-local storage and the roots
//! registry may be written.
//! [`prepare_conversation_store`] restores legacy trash entries and scans for
//! load failures, and [`cleanup_workspace_session_records`] prunes stale
//! session-to-workspace mappings at the end of a run.

use std::sync::Arc;

use camino::Utf8Path;
use crossterm::style::Stylize as _;
use jp_config::{PartialAppConfig, util::build};
use jp_printer::Printer;
use jp_storage::backend::{FsStorageBackend, RecoveryBackend};
use jp_workspace::{
    DEFAULT_STORAGE_DIR, Id, Workspace, roots, session_store::WorkspaceSessionStore, user_data_dir,
};
use tracing::{info, trace, warn};

use crate::{
    USER_WORKSPACES_DIR, cmd, deferred_report,
    error::{Error, Result},
    load_failure, trash_restore,
};

/// What a workspace load is allowed to change about the workspace it opens.
///
/// Opening a workspace is not free of side effects: user-local storage is
/// materialized on first setup, and the checkout announces itself to the roots
/// registry.
/// Both are correct for the workspace a command *runs against*, and wrong for
/// one it merely *reports on*.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoadIntent {
    /// The workspace the command runs against.
    ///
    /// Materializes user-local storage (creating the user-workspace directory,
    /// merging legacy siblings, importing conversations on first setup),
    /// records the checkout in the roots registry, and repairs the stored
    /// workspace ID.
    Run,

    /// A workspace the command only reads.
    ///
    /// Reuses an existing user-workspace directory read-only and writes
    /// nothing: no directory creation, no migration, no import, no registry
    /// entry, no ID write.
    /// Inspecting a workspace therefore cannot change which checkout `recent`
    /// resolves to, nor mint user-local state for a workspace the user never
    /// ran a command in.
    Inspect,
}

/// End-of-run stderr report guards for the conversation store, dropped in field
/// order after command output.
pub(crate) struct StoreReports {
    _trash: Option<deferred_report::DeferredReport>,
    _load_failures: load_failure::LoadFailureNotice,
}

/// Restore any legacy `.trash/` entries (when `fs` is `Some`), scan for
/// conversations that fail validation, and return the deferred stderr report
/// guards.
///
/// A restored draft-only conversation is initialized with `base`, the files and
/// environment layer of this run's configuration.
pub(crate) fn prepare_conversation_store(
    fs: Option<&FsStorageBackend>,
    recovery: Arc<dyn RecoveryBackend>,
    base: &PartialAppConfig,
    printer: &Printer,
) -> Result<StoreReports> {
    // Before the scan, so a restored conversation that still fails to load is
    // reported below.
    let trash = fs.map(|fs| {
        let leftovers = trash_restore::restore_trash(fs, || {
            build(base.clone())
                .map(Arc::new)
                .inspect_err(|error| warn!(%error, "Not restoring drafts from the trash."))
                .ok()
        });
        trash_restore::notice(printer.clone(), &leftovers)
    });

    trace!("Scanning for conversations that do not load.");
    let invalid = recovery.scan().map_err(cmd::Error::from)?;
    let failures: Vec<_> = invalid
        .iter()
        .map(load_failure::LoadFailure::from)
        .collect();

    Ok(StoreReports {
        _trash: trash,
        _load_failures: load_failure::notice(printer.clone(), recovery, &failures),
    })
}

/// Construct the workspace at the given, bootstrap-selected checkout root.
///
/// Root selection lives in [`bootstrap::resolve`]; this only builds the storage
/// backend and [`Workspace`] on top of it.
/// `intent` controls what the load may write; see [`LoadIntent`].
///
/// When `persist` is `false` (`--no-persist`), the workspace is opened [without
/// persistence]: ephemeral queries never write to disk and never block on lock
/// contention, and the run still reads which conversation the session is on
/// without recording one it never persisted.
///
/// [`bootstrap::resolve`]: crate::bootstrap::resolve
/// [without persistence]: Workspace::without_persistence
pub(crate) fn load_workspace(
    root: &Utf8Path,
    persist: bool,
    intent: LoadIntent,
) -> Result<(Workspace, Option<Arc<FsStorageBackend>>)> {
    trace!(root = %root, ?intent, "Opening workspace.");

    // The intent picks the access mode: a command that merely reports on a
    // workspace must not create its user-local storage or repair its stored ID.
    let mut workspace = match intent {
        LoadIntent::Run => Workspace::open(root),
        LoadIntent::Inspect => Workspace::open_read_only(root),
    }
    .map_err(|error| match error {
        jp_workspace::Error::WorkspaceNotFound(_) => Error::Command(cmd::Error::from(format!(
            "Could not locate workspace. Use `{}` to create a new workspace.",
            "jp init".bold().yellow()
        ))),
        error => Error::Workspace(error),
    })?;

    let fs = workspace.fs_storage().cloned();

    if intent == LoadIntent::Run
        && let Some(dir) = fs.as_ref().and_then(|fs| fs.user_storage_path())
    {
        register_checkout(dir, root, workspace.id());
    }

    if !persist {
        workspace = workspace.without_persistence();
    }
    info!(workspace = %workspace.root(), "Using existing workspace.");

    Ok((workspace, fs))
}

/// Announce a checkout in the workspace's roots registry.
///
/// Folds in any pre-registry `storage` symlink and records the checkout so `-w
/// <id>` and `jp w ls` can reach it from anywhere (RFD 087).
/// `user_dir` is the workspace's user-workspace directory, which the caller has
/// already materialized.
fn register_checkout(user_dir: &Utf8Path, root: &Utf8Path, id: &Id) {
    roots::migrate_legacy_symlink(user_dir, id, DEFAULT_STORAGE_DIR);
    if let Err(error) = roots::upsert_root(user_dir, root) {
        warn!(%error, "Failed to record the checkout in the workspace roots registry.");
    }
}

/// Register a checkout without constructing a [`Workspace`].
///
/// `jp w use` records a selection that later runs resolve by ID from anywhere,
/// which only works once the checkout is in the registry.
/// Selecting a checkout no workspace-loading command has run inside yet is
/// exactly the case that needs it.
pub(crate) fn register_workspace_checkout(
    workspaces_dir: &Utf8Path,
    root: &Utf8Path,
    id: &Id,
) -> Result<()> {
    let storage = root.join(DEFAULT_STORAGE_DIR);
    let fs = FsStorageBackend::new(&storage)
        .map_err(jp_workspace::Error::from)?
        .with_user_storage(workspaces_dir, root.file_name(), id.to_string())
        .map_err(jp_workspace::Error::from)?;

    if let Some(dir) = fs.user_storage_path() {
        register_checkout(dir, root, id);
    }
    Ok(())
}

/// Source-split cleanup of the user-global session → active-workspace store.
///
/// A selection stays live while its own recorded checkout still holds the
/// workspace, or while any registered checkout of that workspace ID does;
/// expanding an ID also prunes its dead registry entries opportunistically (RFD
/// 087).
///
/// Checking the recorded checkout directly is what keeps a selection of a
/// checkout the roots registry has not seen yet from being pruned in the same
/// invocation that wrote it.
pub(crate) fn cleanup_workspace_session_records() {
    let Ok(data_dir) = user_data_dir() else {
        return;
    };

    let workspaces_dir = data_dir.join(USER_WORKSPACES_DIR);
    WorkspaceSessionStore::at_user_data_dir(&data_dir).cleanup(&|entry| {
        entry.id().is_some_and(|id| {
            roots::is_live(&entry.root, &id, DEFAULT_STORAGE_DIR)
                || !roots::resolve_live_roots(&workspaces_dir, &id, DEFAULT_STORAGE_DIR).is_empty()
        })
    });
}
