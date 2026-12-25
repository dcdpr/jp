//! Storage backends and on-disk formats for JP workspace data.

pub mod backend;
pub mod error;
pub mod lock;
pub mod value;

pub mod load;
mod location;
mod rebuild;
mod scan;
pub mod validate;

use std::{fs, io, time::SystemTime};

use camino::{Utf8DirEntry, Utf8Path, Utf8PathBuf};
use chrono::{DateTime, NaiveDateTime, Utc};
pub use error::Error;
use jp_conversation::{Conversation, ConversationId, ConversationStream};
use jp_lock::is_orphaned_lock;
pub use load::LoadError;
use relative_path::RelativePath;
use tracing::{trace, warn};

use crate::{
    backend::Projection,
    error::Result,
    scan::ScanCache,
    value::{copy_file, write_json},
};

pub(crate) const METADATA_FILE: &str = "metadata.json";
const EVENTS_FILE: &str = "events.json";
const BASE_CONFIG_FILE: &str = "base_config.json";

/// The files storage owns inside a conversation directory, in write order.
///
/// Anything else in the directory (the query draft, for one) belongs to someone
/// else and is never replaced or removed by a write or a sync.
/// `base_config.json` precedes `events.json` for the reason given in
/// `Storage::persist_conversation_to`.
const MANAGED_FILES: [&str; 3] = [METADATA_FILE, BASE_CONFIG_FILE, EVENTS_FILE];

pub(crate) const CONVERSATIONS_DIR: &str = "conversations";

/// Name prefix for a conversation directory being staged by an import.
///
/// Dot-prefixed so a leftover is invisible to conversation lookups and index
/// scans, both of which match on the bare conversation dirname.
const IMPORT_STAGING_PREFIX: &str = ".import-";
pub(crate) const ARCHIVE_DIR: &str = ".archive";

/// Build the staging directory name an import copies into.
///
/// The name is unique per attempt, so a copy can never land in a tree left by
/// an earlier one.
/// That matters because a merge would publish entries the source no longer has:
/// `copy_dir_all` overwrites the files it copies but removes nothing, so
/// anything surviving from an older generation would be renamed into place
/// alongside the fresh copy.
///
/// The uniqueness suffix goes *after* the conversation dirname so the leading
/// timestamp segment stays intact.
/// The sanitize sweep identifies a leftover by parsing that segment, and can
/// only take the conversation's lock (and so only reap the directory) while it
/// stays parseable.
fn import_staging_dirname(dirname: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());

    format!(
        "{IMPORT_STAGING_PREFIX}{dirname}-{}-{nanos}",
        std::process::id()
    )
}

#[derive(Debug, Clone)]
struct Storage {
    /// The path to the original storage directory.
    root: Utf8PathBuf,

    /// The path to the user storage directory.
    ///
    /// This is used (among other things) to store the active conversation id
    /// that are tied to the current user.
    ///
    /// If unset, user storage is disabled.
    user: Option<Utf8PathBuf>,

    /// Cached validation and event-summary scans, shared across clones.
    scan: ScanCache,
}

impl Storage {
    const SESSIONS_DIR: &'static str = "sessions";

    /// Creates a new Storage instance by creating a temporary directory and
    /// copying the contents of `root` into it.
    pub fn new(root: impl Into<Utf8PathBuf>) -> Result<Self> {
        // Create root storage directory, if needed.
        let root: Utf8PathBuf = root.into();
        if root.exists() {
            if !root.is_dir() {
                return Err(Error::NotDir(root));
            }
        } else {
            fs::create_dir_all(&root)?;
            trace!(path = %root, "Created storage directory.");
        }

        Ok(Self {
            root,
            user: None,
            scan: ScanCache::default(),
        })
    }

    /// Configure user-local storage for workspace `id` under `root`.
    ///
    /// The user-workspace directory is located by ID suffix, so every worktree
    /// and clone of a workspace shares the single directory that already
    /// exists.
    /// When none does, a new `<slug>-<id>` directory is created: `slug`
    /// (typically the workspace directory name) is cosmetic, only ever names a
    /// *new* directory, is never validated, and an absent or empty slug yields
    /// a bare `<id>` directory.
    ///
    /// Before wiring up the directory, a one-time migration runs: any sibling
    /// user-workspace directories for this workspace are merged in, and on
    /// first setup the workspace's conversations are imported so a durable
    /// user-local copy exists.
    pub fn with_user_storage(
        mut self,
        root: &Utf8Path,
        slug: Option<&str>,
        id: impl Into<String>,
    ) -> Result<Self> {
        let id: String = id.into();
        let (path, first_run) = resolve_user_workspace_dir(root, slug, &id);

        migrate_user_storage(root, &id, &path, &self.root, first_run)?;

        if path.exists() {
            if !path.is_dir() {
                return Err(Error::NotDir(path));
            }
        } else {
            fs::create_dir_all(&path)?;
            trace!(path = %path, "Created user storage directory.");
        }

        self.user = Some(path);
        Ok(self)
    }

    /// Attach the *existing* user-workspace directory for workspace `id`.
    ///
    /// Read-only counterpart of [`Self::with_user_storage`]: the directory is
    /// located by the same ID-suffix rule, but nothing is created, no sibling
    /// directories are merged, and no conversations are imported.
    /// User storage stays disabled when the workspace has none yet, so reading
    /// a workspace cannot mint user-local state for it.
    #[must_use]
    pub fn with_existing_user_storage(
        mut self,
        root: &Utf8Path,
        slug: Option<&str>,
        id: &str,
    ) -> Self {
        self.user = find_user_workspace_dir(root, slug, id).filter(|dir| dir.is_dir());
        self
    }

    /// Returns the path to the storage directory.
    #[must_use]
    pub fn path(&self) -> &Utf8Path {
        &self.root
    }

    /// Returns the path to the user storage directory, if configured.
    #[must_use]
    pub fn user_storage_path(&self) -> Option<&Utf8Path> {
        self.user.as_deref()
    }

    /// Return the absolute path to the given relative path, starting from the
    /// storage root.
    #[must_use]
    pub(crate) fn root_with_path(&self, path: &RelativePath) -> Utf8PathBuf {
        Utf8PathBuf::from_path_buf(path.to_logical_path(&self.root))
            .expect("relative path is Unicode, as is the root")
    }

    /// Return the absolute path to the given relative path, starting from the
    /// user storage directory.
    #[must_use]
    pub fn user_storage_with_path(&self, path: &RelativePath) -> Option<Utf8PathBuf> {
        let user = self.user.as_deref()?;
        path.to_logical_path(user).try_into().ok()
    }

    /// Return the absolute path to the given relative path, starting from the
    /// user or workspace storage directory.
    #[must_use]
    pub fn user_or_root_with_path(&self, path: &RelativePath) -> Utf8PathBuf {
        self.user_storage_with_path(path)
            .unwrap_or_else(|| self.root_with_path(path))
    }

    /// Persist a conversation to its configured storage roots.
    ///
    /// The durable user-local copy is always written.
    /// When `projection` is [`Projection::Projected`], a workspace copy is
    /// written too.
    /// With no user-local storage, the conversation is written to workspace
    /// storage only and `projection` is ignored.
    pub fn persist_conversation(
        &self,
        id: &ConversationId,
        metadata: &Conversation,
        events: &ConversationStream,
        projection: Projection,
    ) -> Result<()> {
        let conversations_path = RelativePath::new(CONVERSATIONS_DIR);
        let workspace_dir = self.root_with_path(conversations_path);

        match self.user_storage_with_path(conversations_path) {
            Some(user_dir) => {
                // Import an external (workspace-only) conversation into
                // user-local before its first durable write, so any
                // non-managed files in the committed copy survive.
                import_external_copy(id, metadata.title.as_deref(), &workspace_dir, &user_dir)?;
                // The durable user-local copy always holds the resolved base
                // config; the idempotent write skips it when unchanged.
                Self::persist_conversation_to(&user_dir, id, metadata, events)?;
                if projection == Projection::Projected {
                    Self::persist_conversation_to(&workspace_dir, id, metadata, events)?;
                } else {
                    // Local-only: drop any workspace projection (the
                    // `jp conversation edit --local` toggle).
                    remove_conversation_dirs(id, &workspace_dir)?;
                }
            }
            // No user-local storage: single-write to the workspace.
            None => Self::persist_conversation_to(&workspace_dir, id, metadata, events)?,
        }

        Ok(())
    }

    /// Persist a conversation into a single root's `conversations/` directory.
    ///
    /// The three managed files are written in place via the atomic, idempotent
    /// [`write_json`]: each file is replaced through a temp-file rename only
    /// when its bytes change, so unchanged files keep their modification time
    /// and the conversation directory's inode is stable (a shell `cd`'d into it
    /// is not invalidated).
    ///
    /// When the title changed, the existing directory is renamed into the new
    /// name first — a single atomic syscall that carries over its managed and
    /// non-managed files — and any other stale copies for the id are removed.
    ///
    /// The managed files are:
    ///
    /// - `metadata.json` — lightweight conversation metadata.
    /// - `base_config.json` — the `PartialAppConfig` snapshot, written from
    ///   the resolved in-memory config (the idempotent [`write_json`] skips the
    ///   rewrite when it is unchanged, so an untouched baseline keeps its
    ///   mtime).
    /// - `events.json` — the event stream (config deltas + conversation
    ///   events).
    fn persist_conversation_to(
        conversations_dir: &Utf8Path,
        id: &ConversationId,
        metadata: &Conversation,
        events: &ConversationStream,
    ) -> Result<()> {
        let dir_name = id.to_dirname(metadata.title.as_deref());
        let conv_dir = conversations_dir.join(&dir_name);

        // Bring any existing copy to the current directory name (e.g. after a
        // title change) and drop other stale copies for this id.
        reconcile_conversation_dir(id, conversations_dir, &conv_dir)?;
        write_conversation_files(&conv_dir, metadata, events)
    }

    /// Move a conversation directory into the `.archive/` subdirectory of every
    /// root that holds it.
    ///
    /// A projected conversation lives in both roots, so each copy is archived;
    /// archiving only the first found would leave the other copy live.
    /// Creates each archive directory if needed.
    ///
    /// # Errors
    ///
    /// [`Error::ConversationExists`] when an archive already holds a directory
    /// for the conversation, under any title; nothing is moved in any root.
    pub fn archive_conversation(&self, id: &ConversationId) -> Result<()> {
        self.move_conversation(id, Partition::Live, Partition::Archive)
    }

    /// Move a conversation directory out of `.archive/` back to the live
    /// conversations directory in every root that holds the archived copy.
    ///
    /// # Errors
    ///
    /// [`Error::ConversationExists`] when a root already holds a live directory
    /// for the conversation, under any title; nothing is moved in any root.
    pub fn unarchive_conversation(&self, id: &ConversationId) -> Result<()> {
        self.move_conversation(id, Partition::Archive, Partition::Live)
    }

    /// Move conversation `id` from partition `from` to partition `to` in every
    /// root that holds it in `from`.
    ///
    /// Every root is checked before any directory moves, so a conversation is
    /// never left in `from` in one root and in `to` in the other.
    fn move_conversation(&self, id: &ConversationId, from: Partition, to: Partition) -> Result<()> {
        let prefix = id.to_dirname(None);
        let mut moves = vec![];

        for root in [Some(&self.root), self.user.as_ref()].into_iter().flatten() {
            let conversations = root.join(CONVERSATIONS_DIR);
            let from_dir = from.dir(&conversations);
            let to_dir = to.dir(&conversations);

            let Some(source) = conversation_dirs_for_id(&from_dir, &prefix)
                .into_iter()
                .next()
            else {
                continue;
            };
            if let Some(existing) = conversation_dirs_for_id(&to_dir, &prefix)
                .into_iter()
                .next()
            {
                return Err(Error::ConversationExists {
                    id: *id,
                    from: source,
                    existing,
                });
            }

            let target = to_dir.join(source.file_name().unwrap_or(&prefix));
            moves.push((source, to_dir, target));
        }

        if moves.is_empty() {
            return Err(Error::ConversationNotFound(*id));
        }

        for (source, to_dir, target) in moves {
            fs::create_dir_all(&to_dir).map_err(|error| Error::write_failed(&to_dir, error))?;
            fs::rename(&source, &target)
                .map_err(|error| Error::rename_failed(&source, &target, error))?;
        }

        Ok(())
    }

    /// Load metadata for a conversation in the archive partition.
    pub fn load_archived_conversation_metadata(
        &self,
        id: &ConversationId,
    ) -> std::result::Result<Conversation, crate::LoadError> {
        use crate::load::{LoadErrorInner, load_json};

        let prefix = id.to_dirname(None);
        for root in [Some(&self.root), self.user.as_ref()] {
            let Some(root) = root else {
                continue;
            };

            let archive_dir = root.join(CONVERSATIONS_DIR).join(ARCHIVE_DIR);
            let entry = dir_entries(&archive_dir).find(|e| e.file_name().starts_with(&prefix));

            let Some(entry) = entry else {
                continue;
            };

            let conv_dir = entry.into_path();
            let path = conv_dir.join(METADATA_FILE);
            if !path.is_file() {
                continue;
            }

            let mut conversation: Conversation = load_json(&path)?;
            let summary = self.events_summary(&conv_dir);
            conversation.events_count = summary.count;
            conversation.last_event_at = summary.last_event_at;

            return Ok(conversation);
        }

        Err(crate::LoadError::new(
            build_conversation_dir_prefix(&self.root, id),
            LoadErrorInner::MissingConversationMetadata(*id),
        ))
    }

    /// Remove a conversation's persisted data from disk.
    ///
    /// Removes all directories matching the conversation ID in both workspace
    /// and user storage.
    pub fn remove_conversation(&self, id: &ConversationId) -> Result<()> {
        let conversations_path = RelativePath::new(CONVERSATIONS_DIR);
        let conversations_dir = self.root_with_path(conversations_path);
        let user_conversations_dir = self.user_or_root_with_path(conversations_path);

        for dir in [&conversations_dir, &user_conversations_dir] {
            remove_conversation_dirs(id, dir)?;
        }

        Ok(())
    }

    /// Synchronize a projected conversation's user-local copy from its
    /// workspace copy.
    ///
    /// A managed editor command (`jp conversation edit --events` / `--metadata`
    /// / `--base-config`) edits the workspace copy of a projected or external
    /// conversation.
    /// Copying its managed files over the user-local copy keeps both roots
    /// consistent immediately, rather than deferring to lazy mtime
    /// reconciliation on the next load.
    ///
    /// The user-local directory is renamed to the workspace copy's name when
    /// the title changed, and files that exist only in user-local storage (such
    /// as the query draft) are kept.
    /// A conversation with no user-local copy yet is imported whole, so
    /// non-managed files in the workspace copy are carried across.
    /// A local-only conversation (no workspace copy) is left untouched.
    pub fn sync_projection(&self, id: &ConversationId) -> Result<()> {
        let conversations_path = RelativePath::new(CONVERSATIONS_DIR);
        let Some(user_conversations) = self.user_storage_with_path(conversations_path) else {
            return Ok(());
        };
        let workspace_conversations = self.root_with_path(conversations_path);

        let prefix = id.to_dirname(None);
        let Some(workspace_conv) =
            find_normal_conversation_dir_path(&workspace_conversations, &prefix)
        else {
            return Ok(());
        };

        let dirname = workspace_conv
            .file_name()
            .expect("conversation dir has a name")
            .to_owned();

        // Without a user-local copy, a managed-files-only directory would make
        // every later write skip `import_external_copy`, stranding any
        // non-managed files in the workspace copy.
        if find_normal_conversation_dir_path(&user_conversations, &prefix).is_none() {
            return import_conversation_dir(&workspace_conv, &user_conversations, &dirname);
        }

        let user_conv = user_conversations.join(&dirname);
        reconcile_conversation_dir(id, &user_conversations, &user_conv)?;
        fs::create_dir_all(&user_conv).map_err(|error| Error::write_failed(&user_conv, error))?;
        sync_managed_files(&workspace_conv, &user_conv)
    }

    /// Load a session mapping from user storage.
    ///
    /// Returns `Ok(None)` if user storage is not configured or the mapping file
    /// does not exist.
    /// Returns `Err` on I/O or parse errors.
    pub fn load_session_data<T: serde::de::DeserializeOwned>(
        &self,
        session_key: &str,
    ) -> Result<Option<T>> {
        let Some(sessions_dir) = self.user_storage_with_path(RelativePath::new(Self::SESSIONS_DIR))
        else {
            return Ok(None);
        };

        let path = sessions_dir.join(format!("{session_key}.json"));

        if !path.is_file() {
            return Ok(None);
        }

        value::read_json(&path).map(Some)
    }

    /// Save a session mapping to user storage.
    ///
    /// Creates the sessions directory if it does not exist.
    /// Returns `Err` if user storage is not configured.
    pub fn save_session_data<T: serde::Serialize>(
        &self,
        session_key: &str,
        data: &T,
    ) -> Result<()> {
        let sessions_dir = self
            .user_storage_with_path(RelativePath::new(Self::SESSIONS_DIR))
            .ok_or(Error::NotDir(Utf8PathBuf::from("<no user storage>")))?;

        let path = sessions_dir.join(format!("{session_key}.json"));

        write_json(&path, data)?;
        Ok(())
    }

    /// List orphaned lock files in user storage.
    ///
    /// A lock file is orphaned if no process holds the `flock` on it.
    /// This attempts a non-blocking lock; if it succeeds, the file is orphaned
    /// and its path is returned.
    #[must_use]
    pub fn list_orphaned_lock_files(&self) -> Vec<Utf8PathBuf> {
        let Some(locks_dir) = self.user_storage_with_path(RelativePath::new(lock::LOCKS_DIR))
        else {
            return vec![];
        };
        dir_entries(&locks_dir)
            .filter_map(|entry| {
                let path = entry.into_path();
                if path.extension().is_none_or(|ext| ext != "lock") {
                    return None;
                }

                // Try to acquire the lock. If we succeed, nobody holds it
                // and the file is orphaned.
                is_orphaned_lock(&path).then_some(path)
            })
            .collect()
    }

    /// Build the expected conversation directory path.
    ///
    /// This constructs the path where a conversation *would* be stored,
    /// regardless of whether the directory exists.
    /// Used when creating new conversations or when the caller needs a stable
    /// path before persistence.
    #[must_use]
    pub fn build_conversation_dir(
        &self,
        id: &ConversationId,
        title: Option<&str>,
        user: bool,
    ) -> Utf8PathBuf {
        let conversations_path = RelativePath::new(CONVERSATIONS_DIR);
        let base = if user {
            self.user_or_root_with_path(conversations_path)
        } else {
            self.root_with_path(conversations_path)
        };

        base.join(id.to_dirname(title))
    }

    /// Find the directory path for a conversation by ID.
    ///
    /// Searches both workspace and user storage roots.
    /// Returns `None` if no directory matching the conversation ID exists.
    #[must_use]
    pub fn find_conversation_dir(&self, id: &ConversationId) -> Option<Utf8PathBuf> {
        [Some(&self.root), self.user.as_ref()]
            .into_iter()
            .flatten()
            .find_map(|root| find_conversation_dir_path(root, id))
    }

    /// Find the conversation directory in the user-local store.
    ///
    /// Returns `None` when user-local storage is unconfigured, or when no
    /// directory there matches the ID.
    #[must_use]
    pub fn find_user_local_conversation_dir(&self, id: &ConversationId) -> Option<Utf8PathBuf> {
        let conversations = self.user_storage_with_path(RelativePath::new(CONVERSATIONS_DIR))?;
        find_normal_conversation_dir_path(&conversations, &id.to_dirname(None))
    }

    /// Path to a conversation's `events.json` file, if the directory exists.
    #[must_use]
    pub fn conversation_events_path(&self, id: &ConversationId) -> Option<Utf8PathBuf> {
        self.find_conversation_dir(id).map(|d| d.join(EVENTS_FILE))
    }

    /// Path to a conversation's `metadata.json` file, if the directory exists.
    #[must_use]
    pub fn conversation_metadata_path(&self, id: &ConversationId) -> Option<Utf8PathBuf> {
        self.find_conversation_dir(id)
            .map(|d| d.join(METADATA_FILE))
    }

    /// Path to a conversation's `base_config.json` file, if the directory
    /// exists.
    #[must_use]
    pub fn conversation_base_config_path(&self, id: &ConversationId) -> Option<Utf8PathBuf> {
        self.find_conversation_dir(id)
            .map(|d| d.join(BASE_CONFIG_FILE))
    }

    /// List session mapping files in user storage.
    #[must_use]
    pub fn list_session_files(&self) -> Vec<Utf8PathBuf> {
        let Some(sessions_dir) = self.user_storage_with_path(RelativePath::new(Self::SESSIONS_DIR))
        else {
            return vec![];
        };
        dir_entries(&sessions_dir)
            .filter_map(|entry| {
                let path = entry.into_path();
                if path.extension().is_some_and(|ext| ext == "json") {
                    Some(path)
                } else {
                    None
                }
            })
            .collect()
    }
}

/// Resolve the user-workspace directory for workspace `id`.
///
/// The directory is located by ID suffix (`<id>` or `<slug>-<id>`), never by
/// exact name, so every worktree and clone of a workspace shares the one
/// directory that already exists regardless of the checkout it was cloned into.
/// The returned flag is `true` when none exists yet and one must be created.
///
/// A new directory is named `<slug>-<id>` for human recognition; an absent or
/// empty `slug` yields a bare `<id>` name.
/// The slug only ever names a *new* directory: an existing one is reused as-is
/// and never renamed.
///
/// When several already exist (legacy per-worktree directories), the one whose
/// name matches `<slug>-<id>` wins; otherwise the most recently modified one
/// does.
fn resolve_user_workspace_dir(
    root: &Utf8Path,
    slug: Option<&str>,
    id: &str,
) -> (Utf8PathBuf, bool) {
    if let Some(dir) = find_user_workspace_dir(root, slug, id) {
        return (dir, false);
    }

    let name = match slug.filter(|s| !s.is_empty()) {
        Some(slug) => format!("{slug}-{id}"),
        None => id.to_owned(),
    };
    (root.join(name), true)
}

/// The existing user-workspace directory for workspace `id`, when there is one.
///
/// Applies the same ID-suffix location rule as `Storage::with_user_storage`,
/// and creates nothing: `None` means the workspace has no user-local state yet.
/// `slug` only breaks ties between several existing directories (a legacy
/// per-worktree layout), preferring an exact `<slug>-<id>` match.
#[must_use]
pub fn find_user_workspace_dir(
    root: &Utf8Path,
    slug: Option<&str>,
    id: &str,
) -> Option<Utf8PathBuf> {
    choose_canonical_user_workspace_dir(&matching_user_workspace_dirs(root, id), slug, id)
}

/// List the user-workspace directories whose name resolves to workspace `id`.
///
/// Directories are matched by ID suffix (`<id>` or `<slug>-<id>`) — the same
/// rule [`FsStorageBackend::with_user_storage`] uses to locate one — so
/// callers resolving a workspace ID without a `Storage` at hand (e.g. `-w
/// <id>`) agree with it on which directory belongs to the workspace.
///
/// [`FsStorageBackend::with_user_storage`]: backend::FsStorageBackend::with_user_storage
pub fn matching_user_workspace_dirs(root: &Utf8Path, id: &str) -> Vec<Utf8PathBuf> {
    if !root.is_dir() {
        return vec![];
    }

    let suffix = format!("-{id}");
    dir_entries(root)
        .filter(|entry| {
            let name = entry.file_name();
            name == id || name.ends_with(suffix.as_str())
        })
        .map(Utf8DirEntry::into_path)
        .filter(|path| path.is_dir())
        .collect()
}

/// Pick the canonical user-workspace directory among existing matches, or
/// `None` when there are none.
///
/// An exact `<slug>-<id>` match wins so a returning workspace keeps the
/// directory it recognizes; otherwise the most recently modified one does,
/// breaking mtime ties by name for determinism.
fn choose_canonical_user_workspace_dir(
    dirs: &[Utf8PathBuf],
    slug: Option<&str>,
    id: &str,
) -> Option<Utf8PathBuf> {
    if let Some(slug) = slug.filter(|s| !s.is_empty()) {
        let wanted = format!("{slug}-{id}");
        if let Some(dir) = dirs.iter().find(|d| d.file_name() == Some(wanted.as_str())) {
            return Some(dir.clone());
        }
    }

    dirs.iter()
        .map(|dir| (dir_mtime(dir), dir))
        .max_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)))
        .map(|(_, dir)| dir.clone())
}

/// Migrate user-local storage into the chosen user-workspace directory.
///
/// Merges any sibling directories for this workspace into `target` (kept as-is,
/// never renamed).
/// On the first run for a workspace it also imports the workspace's
/// conversations so they gain a durable user-local copy.
/// Later runs skip the import, leaving conversations committed by other
/// contributors to be imported lazily on first write rather than absorbed
/// eagerly here.
/// Workspace copies are never deleted, so an interrupted run loses no data.
fn migrate_user_storage(
    user_root: &Utf8Path,
    id: &str,
    target: &Utf8Path,
    workspace_root: &Utf8Path,
    first_run: bool,
) -> Result<()> {
    merge_sibling_user_workspace_dirs(user_root, id, target)?;

    if first_run {
        adopt_conversations(workspace_root, target, false)?;
    }

    Ok(())
}

/// Collapse every other user-workspace directory for workspace `id` into
/// `target`.
///
/// Siblings are matched by ID suffix, so legacy per-worktree directories
/// (`<name>-<id>`) and bare `<id>` directories alike are folded in,
/// conversation-by-conversation (the most recently modified copy wins on
/// conflict).
/// `target` itself is skipped and never renamed; once it has absorbed a
/// sibling's conversations and residual entries, the empty sibling is removed.
fn merge_sibling_user_workspace_dirs(
    user_root: &Utf8Path,
    id: &str,
    target: &Utf8Path,
) -> Result<()> {
    for dir in matching_user_workspace_dirs(user_root, id) {
        if dir == *target {
            continue;
        }

        trace!(sibling = %dir, target = %target, "Merging sibling user storage directory.");
        adopt_conversations(&dir, target, true)?;

        // Move any remaining entries (e.g. `sessions`, `roots`) the target
        // lacks. Conversations are handled above; a legacy `storage` symlink
        // is dropped with the dir (the roots registry replaces it, and a live
        // checkout re-registers itself on its next run).
        let residual: Vec<(String, Utf8PathBuf)> = dir_entries(&dir)
            .filter_map(|entry| {
                let name = entry.file_name().to_owned();
                (name != CONVERSATIONS_DIR && name != "storage").then(|| (name, entry.into_path()))
            })
            .collect();
        for (name, from) in residual {
            let dst = target.join(&name);
            if !dst.exists() {
                fs::rename(&from, &dst)?;
            }
        }

        fs::remove_dir_all(&dir)?;
    }

    Ok(())
}

/// Adopt every conversation under `src_root` into `dst_root`, covering both the
/// live and archive partitions.
///
/// With `move_src` the source directories are renamed into place; otherwise
/// they are copied so the originals survive (used when importing workspace
/// conversations, whose workspace copy must remain).
fn adopt_conversations(src_root: &Utf8Path, dst_root: &Utf8Path, move_src: bool) -> Result<()> {
    let src_live = src_root.join(CONVERSATIONS_DIR);
    let dst_live = dst_root.join(CONVERSATIONS_DIR);
    adopt_partition(&src_live, &dst_live, move_src)?;
    adopt_partition(
        &src_live.join(ARCHIVE_DIR),
        &dst_live.join(ARCHIVE_DIR),
        move_src,
    )?;
    Ok(())
}

/// Adopt every conversation directory in a single partition into `dst_part`,
/// keeping the most recently modified copy on conflict.
fn adopt_partition(src_part: &Utf8Path, dst_part: &Utf8Path, move_src: bool) -> Result<()> {
    if !src_part.is_dir() {
        return Ok(());
    }

    let entries: Vec<(ConversationId, Utf8PathBuf)> = dir_entries(src_part)
        .filter_map(|entry| {
            let id = load_conversation_id_from_entry(&entry)?;
            Some((id, entry.into_path()))
        })
        .collect();

    for (id, src_dir) in entries {
        adopt_conversation_dir(&src_dir, dst_part, &id, move_src)?;
    }

    Ok(())
}

/// Ensure `dst_part` holds conversation `id`, preferring the most recently
/// modified copy when both sides already have it.
fn adopt_conversation_dir(
    src_dir: &Utf8Path,
    dst_part: &Utf8Path,
    id: &ConversationId,
    move_src: bool,
) -> Result<()> {
    let existing = find_normal_conversation_dir_path(dst_part, &id.to_dirname(None));
    if let Some(dst_dir) = existing.as_ref()
        && dir_mtime(src_dir) <= dir_mtime(dst_dir)
    {
        return Ok(());
    }

    fs::create_dir_all(dst_part)?;
    if let Some(dst_dir) = existing {
        fs::remove_dir_all(&dst_dir)?;
    }

    let dst_dir = dst_part.join(src_dir.file_name().expect("conversation dir has a name"));
    if move_src {
        fs::rename(src_dir, &dst_dir)?;
    } else {
        copy_dir_all(src_dir, &dst_dir)?;
    }

    Ok(())
}

/// Remove every directory matching conversation `id` from a single
/// `conversations/` directory.
fn remove_conversation_dirs(id: &ConversationId, conversations_dir: &Utf8Path) -> Result<()> {
    for dir in conversation_dirs_for_id(conversations_dir, &id.to_dirname(None)) {
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}

/// Import a workspace-only conversation into user-local storage.
///
/// When the conversation exists in the workspace but not yet in user-local, its
/// whole directory is copied across — preserving non-managed files — to the
/// name the upcoming write will use.
/// A conversation already present in user-local, or one with no workspace copy,
/// is left untouched.
fn import_external_copy(
    id: &ConversationId,
    title: Option<&str>,
    workspace_conversations: &Utf8Path,
    user_conversations: &Utf8Path,
) -> Result<()> {
    let prefix = id.to_dirname(None);
    if find_normal_conversation_dir_path(user_conversations, &prefix).is_some() {
        return Ok(());
    }
    let Some(workspace_conv) = find_normal_conversation_dir_path(workspace_conversations, &prefix)
    else {
        return Ok(());
    };

    import_conversation_dir(&workspace_conv, user_conversations, &id.to_dirname(title))
}

/// Copy conversation directory `src`, non-managed files included, into
/// `user_conversations` under `dirname`.
///
/// The copy lands in a staging directory and is renamed into place, so the
/// import is all-or-nothing: a failed or killed run leaves nothing that later
/// runs can mistake for an imported conversation.
fn import_conversation_dir(
    src: &Utf8Path,
    user_conversations: &Utf8Path,
    dirname: &str,
) -> Result<()> {
    fs::create_dir_all(user_conversations)
        .map_err(|error| Error::write_failed(user_conversations, error))?;

    // Copying straight to the final name would leave a partial directory behind
    // on failure. The next run then finds it, treats the import as already done
    // and skips it forever, while its fresh mtime makes the loader prefer it
    // over the intact workspace copy. Staging plus a rename makes the visible
    // result atomic.
    //
    // The staging name is unique per attempt, so this copy cannot land in a tree
    // an earlier attempt left behind. Reusing one name and clearing it first
    // would make correctness depend on that removal succeeding: a partial
    // failure leaves entries the source no longer has, and the rename publishes
    // them.
    let staging = user_conversations.join(import_staging_dirname(dirname));
    let target = user_conversations.join(dirname);

    // Both cleanups are best-effort: a leftover under a unique name is inert.
    // It is never copied into, `find_normal_conversation_dir_path` cannot match
    // it, and the sanitize sweep reaps it under the conversation's lock.
    if let Err(error) = copy_dir_all(src, &staging) {
        let _err = fs::remove_dir_all(&staging);
        return Err(error);
    }

    if let Err(error) = fs::rename(&staging, &target) {
        let _err = fs::remove_dir_all(&staging);
        return Err(Error::write_failed(&target, error));
    }

    Ok(())
}

/// Make the managed files in conversation directory `dst` match those in `src`.
///
/// Each file present in `src` is copied atomically; one absent from `src` is
/// removed from `dst`, so `dst` never pairs a legacy `events.json` with a stale
/// `base_config.json`.
/// Every other file in `dst` is left alone.
fn sync_managed_files(src: &Utf8Path, dst: &Utf8Path) -> Result<()> {
    for name in MANAGED_FILES {
        let from = src.join(name);
        let to = dst.join(name);
        if from.is_file() {
            copy_file(&from, &to)?;
            continue;
        }

        match fs::remove_file(&to) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(Error::write_failed(&to, error));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Recursively copy directory `src` into `dst`.
///
/// A failure names the destination path it was writing, and reports a full
/// filesystem as [`Error::OutOfSpace`].
fn copy_dir_all(src: &Utf8Path, dst: &Utf8Path) -> Result<()> {
    fs::create_dir_all(dst).map_err(|error| Error::write_failed(dst, error))?;
    for entry in dir_entries(src) {
        let to = dst.join(entry.file_name());
        let is_dir = entry.file_type().is_ok_and(|ty| ty.is_dir());
        let from = entry.into_path();
        if is_dir {
            copy_dir_all(&from, &to)?;
        } else {
            fs::copy(&from, &to).map_err(|error| Error::write_failed(&to, error))?;
        }
    }
    Ok(())
}

/// The most recent modification time among a conversation directory's files.
///
/// Used to pick the freshest copy when the same conversation exists in two
/// roots.
/// Falls back to the directory's own mtime when it holds no readable files.
fn dir_mtime(dir: &Utf8Path) -> SystemTime {
    let mut newest: Option<SystemTime> = None;
    for entry in dir_entries(dir) {
        if let Ok(modified) = fs::metadata(entry.path()).and_then(|m| m.modified()) {
            newest = Some(newest.map_or(modified, |cur| cur.max(modified)));
        }
    }

    newest
        .or_else(|| fs::metadata(dir).and_then(|m| m.modified()).ok())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

fn parse_datetime(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .ok()
        .or_else(|| {
            NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f")
                .ok()
                .map(|dt| dt.and_utc())
        })
}

/// Get the `expires_at` timestamp from the conversation metadata file, if the
/// file exists, and the `expires_at` timestamp is set.
///
/// This is a specialized function that ONLY parses the `expires_at` field in
/// the JSON metadata file, for performance reasons.
fn get_expiring_timestamp(root: &Utf8Path) -> Option<DateTime<Utc>> {
    #[derive(serde::Deserialize)]
    struct RawConversation {
        expires_at: Option<Box<serde_json::value::RawValue>>,
    }
    let path = root.join(METADATA_FILE);
    let bytes = fs::read(&path).ok()?;

    let conversation: RawConversation = match serde_json::from_slice(&bytes) {
        Ok(conversation) => conversation,
        Err(error) => {
            warn!(%error, path = %path, "Error parsing JSON metadata file.");
            return None;
        }
    };

    let ts = conversation.expires_at?;
    let ts = ts.get();
    if ts.len() < 2 || !ts.starts_with('"') || !ts.ends_with('"') {
        return None;
    }

    parse_datetime(&ts[1..ts.len() - 1])
}

/// Ensure conversation `id` lives at `target` within its `conversations/`
/// directory, then remove any other (stale) copies for the same id.
///
/// When the title changed, the existing copy lives under a different name;
/// renaming it into `target` is a single atomic syscall that carries over its
/// managed and non-managed files and preserves the directory inode.
/// Operating per root means a dual-write never touches the copy in the other
/// root.
fn reconcile_conversation_dir(
    id: &ConversationId,
    conversations_dir: &Utf8Path,
    target: &Utf8Path,
) -> Result<()> {
    let prefix = id.to_dirname(None);

    if !target.exists()
        && let Some(src) = conversation_dirs_for_id(conversations_dir, &prefix)
            .into_iter()
            .find(|dir| dir != target)
    {
        fs::rename(&src, target).map_err(|error| Error::write_failed(target, error))?;
    }

    for dir in conversation_dirs_for_id(conversations_dir, &prefix) {
        if dir != *target {
            fs::remove_dir_all(&dir)?;
        }
    }

    Ok(())
}

/// Collect the normal (non-dot-prefixed) conversation directories matching
/// `prefix` (`{prefix}` or `{prefix}-{title}`) in a single `conversations/`
/// directory.
fn conversation_dirs_for_id(conversations_dir: &Utf8Path, prefix: &str) -> Vec<Utf8PathBuf> {
    let dash_prefix = format!("{prefix}-");
    dir_entries(conversations_dir)
        .filter(|entry| {
            let name = entry.file_name();
            (name == prefix || name.starts_with(&dash_prefix)) && entry.path().is_dir()
        })
        .map(Utf8DirEntry::into_path)
        .collect()
}

fn dir_entries(path: impl AsRef<Utf8Path>) -> impl Iterator<Item = Utf8DirEntry> {
    path.as_ref()
        .read_dir_utf8()
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
}

fn find_conversation_dir_path(root: &Utf8Path, id: &ConversationId) -> Option<Utf8PathBuf> {
    let prefix = id.to_dirname(None);
    let conversations = root.join(CONVERSATIONS_DIR);
    find_normal_conversation_dir_path(&conversations, &prefix)
}

fn find_normal_conversation_dir_path(
    conversations: &Utf8Path,
    prefix: &str,
) -> Option<Utf8PathBuf> {
    dir_entries(conversations)
        .find(|entry| entry.file_name().starts_with(prefix))
        .map(Utf8DirEntry::into_path)
}

/// Builds the path prefix to the directory for a given conversation ID.
///
/// This path does NOT include the optional conversation title, so it can't be
/// used directly to load any conversation data, but can be used as a starting
/// point for building the full path to a conversation directory.
///
/// For example, if a conversation `x` has the title `foo`, then
/// `build_conversation_dir_prefix` will return `{root}/conversations/x`, but
/// the actual conversation directory will be `{root}/conversations/x-foo`.
fn build_conversation_dir_prefix(root: &Utf8Path, id: &ConversationId) -> Utf8PathBuf {
    root.join(CONVERSATIONS_DIR).join(id.to_dirname(None))
}

/// Storage partition within a `conversations/` directory.
#[derive(Debug, Clone, Copy)]
enum Partition {
    Live,
    Archive,
}

impl Partition {
    fn dir(self, conversations: &Utf8Path) -> Utf8PathBuf {
        match self {
            Self::Live => conversations.to_path_buf(),
            Self::Archive => conversations.join(ARCHIVE_DIR),
        }
    }
}

/// Write `metadata.json`, `base_config.json`, and `events.json` into
/// `conv_dir`, creating the directory if needed.
///
/// Does not rename or remove sibling directories for the same conversation ID,
/// and preserves any non-managed files in `conv_dir`.
///
/// # Errors
///
/// Returns an error if any file cannot be written.
pub fn write_conversation_files(
    conv_dir: &Utf8Path,
    metadata: &Conversation,
    events: &ConversationStream,
) -> Result<()> {
    fs::create_dir_all(conv_dir).map_err(|error| Error::write_failed(conv_dir, error))?;

    let (base_config, events_json) = events
        .to_parts()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;

    write_json(&conv_dir.join(METADATA_FILE), metadata)?;

    // Write `base_config.json` before `events.json`. The loader picks the
    // current vs legacy format by the presence of `base_config.json`, so for a
    // legacy conversation's first upgrade this ordering ensures an interrupted
    // write never leaves the unreadable "current marker, no base config" state.
    // The worst interrupted state is a fresh `base_config.json` beside a
    // still-legacy `events.json`, which the loader reads back without data
    // loss.
    write_json(&conv_dir.join(BASE_CONFIG_FILE), &base_config)?;

    write_json(&conv_dir.join(EVENTS_FILE), &events_json)?;

    Ok(())
}

/// Return `true` if `dir` contains at least one managed conversation file.
pub(crate) fn holds_managed_files(dir: &Utf8Path) -> bool {
    MANAGED_FILES.iter().any(|name| dir.join(name).exists())
}

pub(crate) fn load_conversation_id_from_entry(entry: &Utf8DirEntry) -> Option<ConversationId> {
    if !entry.file_type().ok()?.is_dir() {
        return None;
    }

    // Skip dot-prefixed entries (e.g., .trash/, .old-*, .staging-*).
    if entry.file_name().starts_with('.') {
        return None;
    }

    ConversationId::try_from_dirname(entry.file_name())
        .inspect_err(|error| {
            warn!(
                %error,
                path = ?entry.path(),
                "Failed to parse ConversationId from directory name. Skipping."
            );
        })
        .ok()
}

// Fixtures for tests: this crate's own, and other crates' tests through the
// `fixtures` feature.
#[cfg(any(test, feature = "fixtures"))]
impl Storage {
    /// Write a minimal valid conversation to the workspace storage root.
    ///
    /// Creates a conversation directory with valid `metadata.json`,
    /// `base_config.json`, and `events.json` files.
    /// For test fixture setup only.
    #[doc(hidden)]
    pub fn write_test_conversation(&self, id: &ConversationId, conversation: &Conversation) {
        let dir = self
            .root
            .join(CONVERSATIONS_DIR)
            .join(id.to_dirname(conversation.title.as_deref()));
        fs::create_dir_all(&dir).unwrap();
        write_json(&dir.join(METADATA_FILE), conversation).unwrap();

        let stream = ConversationStream::new_test();
        let (base_config, events) = stream.to_parts().unwrap();
        write_json(&dir.join(BASE_CONFIG_FILE), &base_config).unwrap();
        write_json(&dir.join(EVENTS_FILE), &events).unwrap();
    }

    /// Read the raw persisted events file content for a conversation.
    ///
    /// Searches both workspace and user storage roots.
    /// Returns `None` if the conversation or its events file doesn't exist.
    /// For test assertions only.
    #[doc(hidden)]
    #[must_use]
    pub fn read_test_events_raw(&self, id: &ConversationId) -> Option<String> {
        [Some(&self.root), self.user.as_ref()]
            .into_iter()
            .flatten()
            .find_map(|root| {
                let dir = find_conversation_dir_path(root, id)?;
                fs::read_to_string(dir.join(EVENTS_FILE)).ok()
            })
    }

    /// Create a conversation directory that fails validation.
    ///
    /// The directory holds a `metadata.json` that is not valid JSON.
    /// For test fixture setup only.
    #[doc(hidden)]
    pub fn create_corrupt_test_conversation_dir(&self, dirname: &str) -> io::Result<()> {
        let dir = self.root.join(CONVERSATIONS_DIR).join(dirname);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join(METADATA_FILE), "not json")
    }
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
