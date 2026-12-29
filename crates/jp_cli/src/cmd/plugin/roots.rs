//! The roots of the launch workspace that a plugin's requests work in.
//!
//! A request names the root it is for by root key (`root_key`), the key the
//! roots registry files the root under ([`jp_workspace::roots`]).
//! [`Roots`] opens a root the first time a request names it.
//! [`Roots::enter`] then puts that root's workspace, storage backend, execution
//! context, and MCP client in [`Ctx`] for as long as the returned [`InRoot`]
//! lives, so the code answering the request reads `Ctx` the way it does for the
//! root `jp` was started in.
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

/// The answer to a request that names no root.
///
/// A plugin built before protocol version 17 sends such a request, and would
/// otherwise act on the launch root whichever root it meant.
const NO_ROOT_KEY: &str = "this plugin sent a request without `root_key`, which says which root \
                           of the workspace the request is for. The plugin was built for an older \
                           `jp`: update it.";

/// The name of a request that names a root, and the root key it carries.
///
/// `None` for a message that depends on no root.
/// The key is empty when the plugin left it out.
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

/// The roots of the launch workspace a plugin host has opened.
pub(super) struct Roots {
    /// The root key of the root `jp` was started in.
    ///
    /// [`Ctx`] holds this root's state whenever no [`InRoot`] is alive.
    launch: String,

    /// The other roots requests have named, by root key.
    opened: HashMap<String, RootState>,
}

impl Roots {
    /// No root opened yet, for a host started in the root `ctx` holds.
    pub(super) fn new(ctx: &Ctx) -> Self {
        Self {
            launch: root_key(ctx.workspace.root()),
            opened: HashMap::new(),
        }
    }

    /// The root key of the root `jp` was started in.
    pub(super) fn launch_key(&self) -> &str {
        &self.launch
    }

    /// Answer `list_roots` with the live roots of the launch workspace, most
    /// recently used first.
    ///
    /// `ctx` has to hold the launch root.
    pub(super) fn list(&self, ctx: &Ctx, id: Option<String>) -> HostToPlugin {
        let mut data: Vec<RootInfo> = live_roots(ctx)
            .iter()
            .map(|entry| root_info(root_key(&entry.path), &entry.path))
            .collect();

        // A workspace without user-local storage has no registry to list the
        // launch root in.
        if !data.iter().any(|root| root.root_key == self.launch) {
            data.insert(0, root_info(self.launch.clone(), ctx.workspace.root()));
        }

        HostToPlugin::Roots(RootsResponse { id, data })
    }

    /// Put the root `key` names in `ctx` until the returned guard is dropped,
    /// opening the root if no earlier request named it.
    ///
    /// `ctx` has to hold the launch root.
    ///
    /// # Errors
    ///
    /// The message to answer the request with: `key` is empty, names no live
    /// root of the launch workspace, or names a root that fails to open.
    pub(super) fn enter<'a>(
        &'a mut self,
        ctx: &'a mut Ctx,
        key: &str,
    ) -> Result<InRoot<'a>, String> {
        if key.is_empty() {
            return Err(NO_ROOT_KEY.to_owned());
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

    /// The opened root `key` names, opening it if it is a live root of the
    /// launch workspace that no earlier request named.
    fn open(&mut self, ctx: &Ctx, key: &str) -> Result<&mut RootState, String> {
        // A root removed from disk since it was opened is no longer a root to
        // run a turn in.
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
                            "`{key}` is not the root key of a live root of this workspace; \
                             `list_roots` lists them"
                        )
                    })?;

                Ok(slot.insert(RootState::open(ctx, &entry.path)?))
            }
        }
    }

    /// Take the drop-time persist failures the opened roots recorded.
    ///
    /// The launch root's own is left in [`Ctx`], where the end of the run
    /// drains it.
    pub(super) fn take_persist_failures(&self) -> Vec<jp_workspace::Error> {
        self.opened
            .values()
            .filter_map(|root| root.workspace.take_persist_failure())
            .collect()
    }
}

/// The live roots of the workspace `ctx` holds, most recently used first.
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

/// The part of [`Ctx`] that belongs to one root.
struct RootState {
    exec: ExecutionContext,
    workspace: Workspace,
    fs_backend: Option<Arc<FsStorageBackend>>,
    recovery: Arc<dyn RecoveryBackend>,

    /// Spawns the root's MCP servers in the root's directory.
    mcp_client: jp_mcp::Client,
}

impl RootState {
    /// Open the root at `path`, for a host whose launch root `ctx` holds.
    fn open(ctx: &Ctx, path: &Utf8Path) -> Result<Self, String> {
        let (mut workspace, fs_backend) =
            load_workspace(path, ctx.workspace.persists(), LoadIntent::Run).map_err(|error| {
                format!("failed to open the root at {path}: {}", error_chain(&error))
            })?;
        let exec = ctx
            .exec
            .for_root(workspace.root().to_owned(), RootSource::Plugin);

        // As at startup: the files and environment layer repairs a stored
        // conversation config that lost a required field, and has to be set
        // before a conversation is read.
        let base =
            load_base_partial(fs_backend.as_deref(), exec.config_cwd()).map_err(|error| {
                format!(
                    "failed to read the configuration of the root at {path}: {}",
                    error_chain(&error)
                )
            })?;
        workspace.set_fallback_config(Arc::new(base));
        workspace.load_conversation_index();

        // Told its servers by each turn, from the turn's configuration.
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

    /// Exchange this state with the state `ctx` holds.
    fn swap(&mut self, ctx: &mut Ctx) {
        mem::swap(&mut self.exec, &mut ctx.exec);
        mem::swap(&mut self.workspace, &mut ctx.workspace);
        mem::swap(&mut self.fs_backend, &mut ctx.fs_backend);
        mem::swap(&mut self.recovery, &mut ctx.recovery);
        mem::swap(&mut self.mcp_client, &mut ctx.mcp_client);
    }
}

/// [`Ctx`], holding the state of the root a request named.
///
/// Dropping it puts the launch root's state back in [`Ctx`], also when the
/// future answering the request is dropped part-way.
pub(super) struct InRoot<'a> {
    ctx: &'a mut Ctx,

    /// The slot of the entered root, which holds the launch root's state for as
    /// long as `ctx` holds the entered root's.
    /// `None` in the launch root.
    entered: Option<&'a mut RootState>,
}

impl<'a> InRoot<'a> {
    /// `ctx` as it is, in the launch root.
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
