//! Workspace roots addressed by command plugin requests.
//!
//! Requests target a root by its root key (`root_key`), matching the key in the
//! roots registry ([`jp_workspace::roots`]).
//! [`Roots`] opens each root lazily when first requested.
//! [`Roots::enter`] swaps that root's workspace, storage backend, execution
//! context, recovery backend, and MCP client into [`Ctx`] for the lifetime of
//! the returned [`InRoot`] guard, so request handlers read [`Ctx`] identically
//! across all roots.
//!
//! See: `docs/rfd/114-plugin-workspace-scope-and-addressing.md`

use std::{
    collections::{HashMap, hash_map::Entry},
    mem,
    ops::{Deref, DerefMut},
    sync::Arc,
};

use camino::Utf8Path;
use indexmap::IndexMap;
use jp_plugin::message::{HostToPlugin, PluginToHost, RootInfo, RootsResponse};
use jp_storage::backend::{FsStorageBackend, RecoveryBackend};
use jp_workspace::{
    DEFAULT_STORAGE_DIR, Workspace,
    roots::{RootEntry, is_live, resolve_live_roots, root_key},
    user_data_dir,
};

use super::dispatch::error_chain;
use crate::{
    Ctx, USER_WORKSPACES_DIR,
    bootstrap::{ExecutionContext, RootSource},
    ctx::recovery_backend,
    load_base_partial,
    workspace_load::{LoadIntent, load_workspace},
};

/// Error returned when a root-scoped request omits `root_key`.
///
/// Plugins built for protocol version 16 or older omit `root_key` and would
/// otherwise act silently on the launch root.
const MISSING_ROOT_KEY_ERROR: &str = "this plugin sent a request without `root_key` to identify \
                                      the target workspace root. Update the plugin for this \
                                      version of `jp`.";

/// Return the request type name and `root_key` for messages that target a root.
///
/// Returns `None` for messages that do not depend on a root.
/// The returned key is empty when the plugin omitted `root_key`.
pub(super) fn addressed_root(message: &PluginToHost) -> Option<(&'static str, &str)> {
    Some(match message {
        PluginToHost::ListConversations(m) => ("list_conversations", &m.root_key),
        PluginToHost::ListConfigs(m) => ("list_configs", &m.root_key),
        PluginToHost::ReadEvents(m) => ("read_events", &m.root_key),
        PluginToHost::ReadConfig(m) => ("read_config", &m.root_key),
        PluginToHost::ArchiveConversation(m) => ("archive_conversation", &m.root_key),
        PluginToHost::ReadDraft(m) => ("read_draft", &m.root_key),
        PluginToHost::WriteDraft(m) => ("write_draft", &m.root_key),
        PluginToHost::SetTitle(m) => ("set_title", &m.root_key),
        PluginToHost::Query(m) => ("query", &m.root_key),
        PluginToHost::Compact(m) => ("compact", &m.root_key),

        PluginToHost::Ready(_)
        | PluginToHost::ListRoots(_)
        | PluginToHost::Compose(_)
        | PluginToHost::EditFiles(_)
        | PluginToHost::Interrupt(_)
        | PluginToHost::Print(_)
        | PluginToHost::Log(_)
        | PluginToHost::Describe(_)
        | PluginToHost::ToolOutcome(_)
        | PluginToHost::Exit(_) => return None,
    })
}

/// Workspace roots opened by a plugin host.
pub(super) struct Roots {
    /// Root key of the workspace root where `jp` started.
    ///
    /// [`Ctx`] holds this root's state whenever no [`InRoot`] guard is active.
    launch: String,

    /// Non-launch roots opened on demand, keyed by root key.
    opened: HashMap<String, RootState>,
}

impl Roots {
    /// Create a root tracker initialized with the launch root in `ctx`.
    pub(super) fn new(ctx: &Ctx) -> Self {
        Self {
            launch: root_key(ctx.workspace.root()),
            opened: HashMap::new(),
        }
    }

    /// Return the root key of the workspace root where `jp` started.
    pub(super) fn launch_key(&self) -> &str {
        &self.launch
    }

    /// Build a `roots` response containing all live roots of the launch
    /// workspace, most recently used first.
    ///
    /// Requires `ctx` to hold the launch root.
    pub(super) fn list(&self, ctx: &Ctx, id: Option<String>) -> HostToPlugin {
        let mut data: Vec<RootInfo> = live_roots(ctx)
            .iter()
            .map(|entry| root_info(root_key(&entry.path), &entry.path))
            .collect();

        // A workspace without user-local storage has no roots registry, so
        // ensure the launch root is still included.
        if !data.iter().any(|root| root.root_key == self.launch) {
            data.insert(0, root_info(self.launch.clone(), ctx.workspace.root()));
        }

        HostToPlugin::Roots(RootsResponse { id, data })
    }

    /// Swap the root identified by `key` into `ctx` until the returned guard is
    /// dropped, opening the root on first use.
    ///
    /// Requires `ctx` to hold the launch root.
    ///
    /// # Errors
    ///
    /// Returns an error message when `key` is empty, does not match a live root
    /// of the launch workspace, or fails to open.
    pub(super) fn enter<'a>(
        &'a mut self,
        ctx: &'a mut Ctx,
        key: &str,
    ) -> Result<InRoot<'a>, String> {
        if key.is_empty() {
            return Err(MISSING_ROOT_KEY_ERROR.to_owned());
        }
        if key == self.launch {
            return Ok(InRoot::launch(ctx));
        }

        let root = self.open(ctx, key)?;
        root.swap(ctx);

        Ok(InRoot {
            ctx,
            entered: Some(root),
        })
    }

    /// Return the opened [`RootState`] for `key`, opening it if it is a live
    /// root of the launch workspace.
    fn open(&mut self, ctx: &Ctx, key: &str) -> Result<&mut RootState, String> {
        // Evict cached roots whose directory has been removed from disk.
        if self.opened.get(key).is_some_and(|root| {
            !is_live(
                root.workspace.root(),
                ctx.workspace.id(),
                DEFAULT_STORAGE_DIR,
            )
        }) {
            self.opened.remove(key);
        }

        match self.opened.entry(key.to_owned()) {
            Entry::Occupied(root) => Ok(root.into_mut()),
            Entry::Vacant(slot) => {
                let entry = live_roots(ctx)
                    .into_iter()
                    .find(|entry| root_key(&entry.path) == key)
                    .ok_or_else(|| {
                        format!(
                            "`{key}` does not match any live root of this workspace; call \
                             `list_roots` to list valid root keys"
                        )
                    })?;

                Ok(slot.insert(RootState::open(ctx, &entry.path)?))
            }
        }
    }

    /// Drain drop-time persist failures recorded by opened non-launch roots.
    ///
    /// The launch root's failure remains on [`Ctx`] to be drained at command
    /// exit.
    pub(super) fn take_persist_failures(&self) -> Vec<jp_workspace::Error> {
        self.opened
            .values()
            .filter_map(|root| root.workspace.take_persist_failure())
            .collect()
    }
}

/// Return live roots of the workspace in `ctx`, ordered most recently used
/// first.
fn live_roots(ctx: &Ctx) -> Vec<RootEntry> {
    let Ok(data_dir) = user_data_dir() else {
        return vec![];
    };

    resolve_live_roots(
        &data_dir.join(USER_WORKSPACES_DIR),
        ctx.workspace.id(),
        DEFAULT_STORAGE_DIR,
    )
}

fn root_info(root_key: String, path: &Utf8Path) -> RootInfo {
    RootInfo {
        root_key,
        name: path.file_name().unwrap_or(path.as_str()).to_owned(),
        path: path.to_owned(),
    }
}

/// Per-root fields swapped into [`Ctx`] while handling a request.
struct RootState {
    exec: ExecutionContext,
    workspace: Workspace,
    fs_backend: Option<Arc<FsStorageBackend>>,
    recovery: Arc<dyn RecoveryBackend>,

    /// MCP client configured to spawn servers in this root's working directory.
    mcp_client: jp_mcp::Client,
}

impl RootState {
    /// Open the workspace root at `path` using the invocation settings in
    /// `ctx`.
    fn open(ctx: &Ctx, path: &Utf8Path) -> Result<Self, String> {
        // `Inspect`, although turns write through this workspace: `Run` records
        // the checkout as used, so a plugin that only reads from each root
        // would decide which checkout `jp -w recent` selects. `Inspect` wires
        // the same storage for a root found in the roots registry, because the
        // registry is stored in the user-workspace directory `Run` would
        // create.
        let (mut workspace, fs_backend) =
            load_workspace(path, ctx.workspace.persists(), LoadIntent::Inspect).map_err(
                |error| format!("failed to open root at {path}: {}", error_chain(&error)),
            )?;
        let exec = ctx
            .exec
            .for_root(workspace.root().to_owned(), RootSource::Plugin);

        // Match startup loading: the files-and-env base layer fills missing
        // required fields when reading stored conversation configs, so set it
        // before loading conversations.
        let base =
            load_base_partial(fs_backend.as_deref(), exec.config_cwd()).map_err(|error| {
                format!(
                    "failed to read configuration for root at {path}: {}",
                    error_chain(&error)
                )
            })?;
        workspace.set_fallback_config(Arc::new(base));
        workspace.load_conversation_index();

        // Servers are populated per turn from the turn's resolved
        // configuration.
        let mcp_client = jp_mcp::Client::new(IndexMap::new())
            .with_child_cwd(exec.child_cwd().map(|cwd| cwd.as_std_path().to_path_buf()));

        Ok(Self {
            recovery: recovery_backend(fs_backend.as_ref(), workspace.persists()),
            exec,
            workspace,
            fs_backend,
            mcp_client,
        })
    }

    /// Swap this root's state with the corresponding fields in `ctx`.
    fn swap(&mut self, ctx: &mut Ctx) {
        mem::swap(&mut self.exec, &mut ctx.exec);
        mem::swap(&mut self.workspace, &mut ctx.workspace);
        mem::swap(&mut self.fs_backend, &mut ctx.fs_backend);
        mem::swap(&mut self.recovery, &mut ctx.recovery);
        mem::swap(&mut self.mcp_client, &mut ctx.mcp_client);
    }
}

/// RAII guard that keeps a target root's state active in [`Ctx`].
///
/// Restores the launch root's state on drop, including when an async request
/// future is dropped before completion.
pub(super) struct InRoot<'a> {
    ctx: &'a mut Ctx,

    /// Swapped-out launch root state for a non-launch root, or `None` when
    /// targeting the launch root directly.
    entered: Option<&'a mut RootState>,
}

impl<'a> InRoot<'a> {
    /// Wrap `ctx` directly without swapping when already targeting the launch
    /// root.
    pub(super) fn launch(ctx: &'a mut Ctx) -> Self {
        Self { ctx, entered: None }
    }
}

impl Deref for InRoot<'_> {
    type Target = Ctx;

    fn deref(&self) -> &Ctx {
        self.ctx
    }
}

impl DerefMut for InRoot<'_> {
    fn deref_mut(&mut self) -> &mut Ctx {
        self.ctx
    }
}

impl Drop for InRoot<'_> {
    fn drop(&mut self) {
        if let Some(root) = &mut self.entered {
            root.swap(self.ctx);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
