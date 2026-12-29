//! Pre-workspace bootstrap (RFD 087).
//!
//! Selecting a workspace by ID or path happens *before* a [`Workspace`] exists,
//! so a dedicated bootstrap step owns the pre-workspace resolution: it resolves
//! the launch cwd, selects a concrete checkout root, and derives the working
//! directory for spawned children — once, up front.
//!
//! Consumers (workspace construction, config loading, MCP and plugin spawns,
//! local tools) receive the resolved [`ExecutionContext`] explicitly instead of
//! re-deriving values from the process cwd at each call site, which is what
//! keeps the launch-cwd / root / child-cwd distinction from collapsing.

use std::io;

use camino::{Utf8Path, Utf8PathBuf};
use chrono::Utc;
use crossterm::style::Stylize as _;
#[expect(
    clippy::disallowed_types,
    reason = "T-21aem2e: not yet opened through jp_inquire"
)]
use inquire::Select;
use jp_workspace::{
    Id, Workspace,
    roots::{self, RootEntry},
    session::Session,
    session_store::WorkspaceSelection,
};
use tracing::{debug, warn};

use crate::{
    DEFAULT_STORAGE_DIR,
    cmd::{
        self,
        workspace::target::{self as workspace_target, ResolvedTarget, TargetEnv, WorkspaceTarget},
    },
    error::Result,
};

/// What a command needs from the workspace bootstrap.
///
/// The workspace-level analog of a command's conversation load request
/// (`conversation_load_request`): the bootstrap step reads this declaration and
/// only runs workspace resolution when the command asks for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkspaceRequirement {
    /// No workspace is bootstrapped.
    ///
    /// The downstream consumers that assume a root — config loading, MCP and
    /// plugin child cwd, path parsing — simply do not run.
    None,

    /// The workspace is the command's *subject* rather than its context.
    ///
    /// `jp w show <id>` reports on a workspace instead of running inside one,
    /// and `jp w use <id>` records a selection for later runs to resolve.
    /// Both resolve their own [`WorkspaceTarget`] against the pre-workspace
    /// [`TargetEnv`], from outside every workspace and possibly to no workspace
    /// at all, so selecting a root on their behalf would answer a question they
    /// have not asked.
    Subject,

    /// Resolve a workspace root and open its [`Workspace`] read-only, skipping
    /// startup steps that modify the store.
    ///
    /// Used by `jp doctor` so the report reflects the store's exact on-disk
    /// state without running trash restoration or startup cleanup.
    Diagnose,

    /// Resolve a root, construct the [`Workspace`], and load the conversation
    /// index.
    Load,

    /// Load a workspace if one is targeted, contains the launch cwd, or is
    /// active in the session; otherwise run without a workspace.
    ///
    /// Never opens the workspace picker, since running outside a workspace is
    /// valid for commands with this requirement.
    Optional,
}

/// How root selection handles the case where no workspace is targeted, found
/// from the launch cwd, or active in the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MissingRoot {
    /// Open the workspace picker when interactive, or fail with guidance.
    Ask,

    /// Return `Ok(None)` without opening the picker.
    Skip,
}

/// How the workspace root was selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RootSource {
    /// Derived from the launch cwd by walking up the directory tree.
    Cwd,

    /// An explicit `--workspace <path>` target.
    CliPath,

    /// An explicit `--workspace <id>` target, expanded through the workspace's
    /// roots registry.
    CliId,

    /// An explicit `--workspace` keyword target (`s`, `l`, `?`, free text).
    CliSelector,

    /// The session's active workspace, from the user-global session store (`jp
    /// w use`).
    SessionActive,

    /// The interactive picker fallback, resolving this run only.
    Picker,

    /// A workspace root selected by a command plugin request.
    Plugin,
}

/// The bootstrap-resolved execution context.
///
/// A from-anywhere run keeps three directories distinct, which coincide only
/// when JP runs from inside the workspace it operates on:
///
/// - **launch cwd** — where the user invoked `jp`.
/// - **workspace root** — the selected checkout root.
/// - **child cwd** — the working directory spawned children inherit.
#[derive(Debug)]
pub(crate) struct ExecutionContext {
    /// Where the user invoked `jp`.
    ///
    /// The shell completed any relative path argument against this directory,
    /// so user-typed relative paths resolve against it — never against the
    /// workspace root.
    pub(crate) launch_cwd: Utf8PathBuf,

    /// The selected checkout root.
    pub(crate) root: Utf8PathBuf,

    /// The launch cwd's own workspace root, when it is inside one.
    ///
    /// `None` when `jp` was invoked outside every workspace.
    /// Kept alongside [`Self::root`] so a run can tell that it operates on a
    /// workspace other than the one the user is standing in.
    cwd_root: Option<Utf8PathBuf>,

    /// The working directory for spawned children, when it differs from the
    /// process cwd.
    ///
    /// See [`Self::child_cwd`].
    child_cwd: Option<Utf8PathBuf>,

    /// How [`Self::root`] was selected.
    pub(crate) source: RootSource,
}

impl ExecutionContext {
    /// Build an execution context targeting `root` within the same invocation.
    ///
    /// Preserves the invocation's `launch_cwd`.
    /// Spawned children and config loading use `root` as their working
    /// directory unless `launch_cwd` is already inside `root`, in which case
    /// children inherit the process cwd.
    pub(crate) fn for_root(&self, root: Utf8PathBuf, source: RootSource) -> Self {
        Self {
            launch_cwd: self.launch_cwd.clone(),
            child_cwd: child_cwd(self.cwd_root.as_deref(), &root),
            root,
            cwd_root: self.cwd_root.clone(),
            source,
        }
    }

    /// The working directory spawned MCP servers, plugins, and local tools
    /// inherit.
    ///
    /// `Some` — holding the workspace root — when JP operates on a workspace
    /// whose root is not the launch cwd's own workspace: children then run as
    /// if launched from the selected root.
    /// `None` when JP runs from inside the selected workspace: children inherit
    /// the process cwd unchanged.
    pub(crate) fn child_cwd(&self) -> Option<&Utf8Path> {
        self.child_cwd.as_deref()
    }

    /// The directory config loading treats as the invocation directory.
    ///
    /// The `$CWD/.jp.{toml,json,yaml}` chain loads from here: the selected
    /// workspace root for a from-anywhere run (config loads as if launched from
    /// there), the launch cwd otherwise (so a subdirectory's `.jp.toml` chain
    /// keeps loading as it does today).
    pub(crate) fn config_cwd(&self) -> &Utf8Path {
        self.child_cwd().unwrap_or(&self.launch_cwd)
    }

    /// The chrome line announcing that this run operates on a workspace other
    /// than the one the user is standing in.
    ///
    /// `None` unless the root came from the session-active workspace while the
    /// launch cwd sits in a different one: an explicit `--workspace` was typed
    /// this invocation, a cwd-derived root is the directory the user is in, and
    /// standing outside every workspace leaves no competing answer to name.
    pub(crate) fn foreign_root_notice(&self) -> Option<String> {
        if self.source != RootSource::SessionActive {
            return None;
        }

        let cwd_root = self.cwd_root.as_ref()?;
        if same_dir(cwd_root, &self.root) {
            return None;
        }

        Some(format!(
            "using session workspace {} (cwd: {})",
            self.root.to_string().bold().yellow(),
            cwd_root.to_string().bold().grey(),
        ))
    }
}

/// Resolve the execution context for this invocation.
///
/// The interactive precedence ladder (RFD 087):
///
/// 1. An explicit `--workspace` target wins.
/// 2. Else a session **sticky** to its active workspace keeps using it, even
///    when the cwd resolves elsewhere.
/// 3. Else, when the cwd and the session-active workspace disagree, a prompt
///    decides — and can record the cwd as the new selection (`C`) or pin the
///    session sticky (`A`).
/// 4. Else the launch cwd's own workspace.
/// 5. Else the session-active workspace, while the workspace still has a live
///    checkout — recovering through surviving checkouts when the recorded one
///    is gone.
/// 6. Else the picker, resolving this run only.
///
/// Non-interactive runs ignore the session layer entirely (steps 2–3 and
/// 5–6), so scripts never depend on hidden per-session state.
/// Interactive runs without a session identity have no record for steps 2–3
/// and 5 to read, and take steps 4 and 6 only.
///
/// Resolution may *repair* the session's recorded selection when its checkout
/// is gone, but never creates one: attaching a workspace to a session is `jp w
/// use`'s job, or the `C` / `A` answers to the conflict prompt.
pub(crate) fn resolve(
    target: Option<&WorkspaceTarget>,
    session: Option<&Session>,
    no_interactive: bool,
) -> Result<ExecutionContext> {
    let env = TargetEnv::new(session, no_interactive)?;
    resolve_from(&env, target)
}

/// Resolve the execution context for a command's [`WorkspaceRequirement`].
///
/// For [`WorkspaceRequirement::Optional`], returns `Ok(None)` when no workspace
/// is found instead of opening the picker or failing; an explicit `--workspace`
/// target that does not resolve still returns an error.
/// Every other requirement resolves identically to [`resolve`].
pub(crate) fn resolve_for(
    requirement: WorkspaceRequirement,
    target: Option<&WorkspaceTarget>,
    session: Option<&Session>,
    no_interactive: bool,
) -> Result<Option<ExecutionContext>> {
    let env = TargetEnv::new(session, no_interactive)?;

    match requirement {
        WorkspaceRequirement::Optional => resolve_optional_from(&env, target),
        WorkspaceRequirement::None
        | WorkspaceRequirement::Subject
        | WorkspaceRequirement::Diagnose
        | WorkspaceRequirement::Load => resolve_from(&env, target).map(Some),
    }
}

/// [`resolve`], with the environment passed explicitly.
fn resolve_from(env: &TargetEnv<'_>, target: Option<&WorkspaceTarget>) -> Result<ExecutionContext> {
    let (root, source) =
        select_root(env, target, MissingRoot::Ask)?.ok_or_else(|| no_workspace_error(env))?;

    Ok(build_context(env, root, source))
}

/// [`resolve_for`] with [`WorkspaceRequirement::Optional`], with the
/// environment passed explicitly.
fn resolve_optional_from(
    env: &TargetEnv<'_>,
    target: Option<&WorkspaceTarget>,
) -> Result<Option<ExecutionContext>> {
    Ok(select_root(env, target, MissingRoot::Skip)?
        .map(|(root, source)| build_context(env, root, source)))
}

/// Select the checkout root and its [`RootSource`].
///
/// Returns `Ok(None)` only with [`MissingRoot::Skip`] when no workspace is
/// found.
fn select_root(
    env: &TargetEnv<'_>,
    target: Option<&WorkspaceTarget>,
    absent: MissingRoot,
) -> Result<Option<(Utf8PathBuf, RootSource)>> {
    Ok(Some(match target {
        // An explicit target wins.
        Some(target) => match workspace_target::resolve(target, env)? {
            ResolvedTarget::Help => {
                return Err(cmd::Error::from(workspace_target::help()).into());
            }
            // `-w cwd`: resolve from the launch directory — explicitly, so
            // the session layer does not apply.
            ResolvedTarget::Cwd => (cwd_root(env)?, RootSource::Cwd),
            ResolvedTarget::Root(selected) => (selected.root, source_for(target)),
        },

        // No explicit target: the session record applies only to interactive
        // runs with a session identity. Without one, an interactive run can
        // still be asked, since the picker records nothing; scripts resolve
        // from the cwd or error with guidance.
        None => match (env.session, env.interactive) {
            (Some(session), true) => return ladder(env, session, absent),
            (_, interactive) => {
                match Workspace::find_root(env.launch_cwd.clone(), DEFAULT_STORAGE_DIR) {
                    Some(cwd) => (cwd, RootSource::Cwd),
                    None if interactive => return resolve_missing_root(env, absent),
                    None if absent == MissingRoot::Skip => return Ok(None),
                    None => return Err(no_workspace_error(env)),
                }
            }
        },
    }))
}

/// The execution context for `root`, selected by `source`.
fn build_context(env: &TargetEnv<'_>, root: Utf8PathBuf, source: RootSource) -> ExecutionContext {
    // A cwd-derived root is the launch cwd's workspace by construction; every
    // other source has to look it up to know whether the two agree.
    let cwd_root = if matches!(source, RootSource::Cwd) {
        Some(root.clone())
    } else {
        Workspace::find_root(env.launch_cwd.clone(), DEFAULT_STORAGE_DIR)
    };

    ExecutionContext {
        launch_cwd: env.launch_cwd.clone(),
        child_cwd: child_cwd(cwd_root.as_deref(), &root),
        root,
        cwd_root,
        source,
    }
}

/// Return the working directory for child processes in `root` when it differs
/// from the process cwd.
///
/// Children run in `root` whenever `root` differs from `cwd_root`.
/// When the process was launched from inside `root`, returns `None` so children
/// inherit the process cwd.
fn child_cwd(cwd_root: Option<&Utf8Path>, root: &Utf8Path) -> Option<Utf8PathBuf> {
    (!cwd_root.is_some_and(|cwd_root| same_dir(cwd_root, root))).then(|| root.to_owned())
}

/// Handle the case where no workspace root was found: open the picker for
/// [`MissingRoot::Ask`], or return `Ok(None)` for [`MissingRoot::Skip`].
fn resolve_missing_root(
    env: &TargetEnv<'_>,
    absent: MissingRoot,
) -> Result<Option<(Utf8PathBuf, RootSource)>> {
    match absent {
        MissingRoot::Ask => picker(env).map(Some),
        MissingRoot::Skip => Ok(None),
    }
}

/// The `RootSource` an explicit, root-producing target maps to.
fn source_for(target: &WorkspaceTarget) -> RootSource {
    match target {
        WorkspaceTarget::Path(_) => RootSource::CliPath,
        WorkspaceTarget::Id(_) | WorkspaceTarget::Stdin => RootSource::CliId,
        WorkspaceTarget::Session
        | WorkspaceTarget::SessionPicker
        | WorkspaceTarget::Picker
        | WorkspaceTarget::Recent
        | WorkspaceTarget::Fuzzy(_) => RootSource::CliSelector,
        WorkspaceTarget::Cwd | WorkspaceTarget::Help => {
            unreachable!("resolved before source mapping")
        }
    }
}

/// The launch cwd's own workspace, or the no-workspace error.
fn cwd_root(env: &TargetEnv<'_>) -> Result<Utf8PathBuf> {
    Workspace::find_root(env.launch_cwd.clone(), DEFAULT_STORAGE_DIR)
        .ok_or_else(|| no_workspace_error(env))
}

/// The no-target precedence ladder (RFD 087 steps 2–6): sticky pin, conflict
/// prompt, cwd, session-active workspace, picker.
///
/// Only reached interactively with a session identity, because steps 2–3 and 5
/// read the session's record.
fn ladder(
    env: &TargetEnv<'_>,
    session: &Session,
    absent: MissingRoot,
) -> Result<Option<(Utf8PathBuf, RootSource)>> {
    let cwd = Workspace::find_root(env.launch_cwd.clone(), DEFAULT_STORAGE_DIR);

    let mapping = env.store.load(session);
    let sticky = mapping.as_ref().is_some_and(|mapping| mapping.sticky);
    let active = mapping
        .and_then(|mapping| mapping.history.into_iter().next())
        .and_then(|entry| active_workspace(env, entry));

    let selected = match (active, cwd) {
        // Step 2: a sticky session keeps its active workspace, even when the
        // cwd resolves elsewhere.
        (Some(active), _) if sticky => {
            active_root(env, session, active).map(|root| (root, RootSource::SessionActive))
        }

        // Step 3: the cwd and the active workspace disagree — prompt.
        (Some(active), Some(cwd)) if !active.covers(&cwd) => {
            let choice = conflict_choice(&active, &cwd)?;
            apply_conflict_choice(env, session, choice, active, cwd)
        }

        // Step 4: cwd wins when present.
        (_, Some(cwd)) => Ok((cwd, RootSource::Cwd)),

        // Step 5: the session-active workspace, while it has a live checkout.
        (Some(active), None) => {
            active_root(env, session, active).map(|root| (root, RootSource::SessionActive))
        }

        // Step 6: no workspace found; open the picker or skip.
        (None, None) => return resolve_missing_root(env, absent),
    };

    selected.map(Some)
}

/// The session's active workspace selection, resolved against liveness.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ActiveWorkspace {
    /// The recorded checkout root is still live.
    Live {
        /// The recorded checkout root.
        root: Utf8PathBuf,
    },

    /// The recorded checkout is gone, but the workspace ID still has live
    /// checkouts to recover through (RFD 087's reprompt).
    Recoverable {
        /// The workspace ID recovery expands.
        id: Id,

        /// The ID's surviving live checkouts.
        candidates: Vec<RootEntry>,
    },
}

impl ActiveWorkspace {
    /// Whether `cwd_root` is a checkout this selection already denotes, so
    /// standing inside the active workspace never prompts.
    fn covers(&self, cwd_root: &Utf8Path) -> bool {
        match self {
            Self::Live { root } => same_dir(root, cwd_root),
            // The recorded checkout is gone; when the cwd is one of the
            // workspace's surviving checkouts, a prompt would offer two
            // spellings of the same recovery answer — cwd wins instead.
            Self::Recoverable { candidates, .. } => candidates
                .iter()
                .any(|entry| same_dir(&entry.path, cwd_root)),
        }
    }

    /// The prompt-facing description of the active side.
    fn display(&self) -> String {
        match self {
            Self::Live { root } => root.to_string(),
            Self::Recoverable { id, candidates } => {
                format!("{id} (recorded checkout gone; {} live)", candidates.len())
            }
        }
    }
}

/// Resolve the session's recorded selection to its live state.
///
/// `None` when nothing usable remains — no parseable ID, or a workspace with
/// no live checkout left — which drops the selection out of the ladder; the
/// source-split cleanup pass prunes the record itself.
fn active_workspace(env: &TargetEnv<'_>, entry: WorkspaceSelection) -> Option<ActiveWorkspace> {
    let Some(id) = entry.id() else {
        debug!(
            root = %entry.root,
            "Session-active record holds an unparseable workspace ID; ignoring it."
        );
        return None;
    };

    if roots::is_live(&entry.root, &id, DEFAULT_STORAGE_DIR) {
        return Some(ActiveWorkspace::Live { root: entry.root });
    }

    // The recorded checkout is gone: recover through the ID's surviving
    // checkouts (RFD 087's reprompt-on-missing-workspace).
    let candidates = roots::resolve_live_roots(&env.workspaces_dir, &id, DEFAULT_STORAGE_DIR);
    if candidates.is_empty() {
        debug!(
            root = %entry.root,
            workspace = %id,
            "Session-active workspace has no live checkout left; falling through."
        );
        return None;
    }

    debug!(
        root = %entry.root,
        workspace = %id,
        "Session-active checkout is gone; recovering through the workspace's surviving checkouts."
    );
    Some(ActiveWorkspace::Recoverable { id, candidates })
}

/// The concrete checkout root of the active workspace.
///
/// A live recorded root is used directly.
/// Recovery uses one surviving checkout directly and prompts among several (RFD
/// 087); the recovered choice repairs the session record, so the next run does
/// not recover again.
fn active_root(
    env: &TargetEnv<'_>,
    session: &Session,
    active: ActiveWorkspace,
) -> Result<Utf8PathBuf> {
    match active {
        ActiveWorkspace::Live { root } => Ok(root),
        ActiveWorkspace::Recoverable { id, candidates } => {
            let selected = workspace_target::select_root(&id, candidates, env.interactive)?;

            if let Err(error) = env
                .store
                .record_selection(session, &id, &selected.root, Utc::now())
            {
                warn!(%error, "Failed to repair the session's active workspace record.");
            }

            Ok(selected.root)
        }
    }
}

/// A resolution of the cwd-vs-active conflict (RFD 087's `[c/C/a/A/q]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConflictChoice {
    /// `c` — use the cwd workspace for this run.
    Current,

    /// `C` — use the cwd workspace and record it as the session's active one.
    CurrentAndSelect,

    /// `a` — use the active workspace for this run.
    Active,

    /// `A` — use the active workspace and pin the session **sticky** to it.
    ActiveAndStick,

    /// `q` — quit without running the command.
    Quit,
}

/// The conflict prompt's rows, mirroring the RFD's `[c/C/a/A/q]` sketch.
const CONFLICT_ROWS: [(&str, ConflictChoice); 5] = [
    ("c - use current workspace", ConflictChoice::Current),
    (
        "C - use current workspace and make it session-active",
        ConflictChoice::CurrentAndSelect,
    ),
    ("a - use active workspace", ConflictChoice::Active),
    (
        "A - use active workspace and keep the session sticky to it",
        ConflictChoice::ActiveAndStick,
    ),
    ("q - quit without running command", ConflictChoice::Quit),
];

/// Prompt for a conflict resolution, writing to stderr.
fn conflict_choice(active: &ActiveWorkspace, cwd: &Utf8Path) -> Result<ConflictChoice> {
    let message = format!(
        "The current directory is workspace `{cwd}`, but this session's active workspace is `{}`. \
         How to proceed?",
        active.display()
    );

    let labels: Vec<&str> = CONFLICT_ROWS.iter().map(|(label, _)| *label).collect();
    let mut writer = io::stderr();
    #[expect(
        clippy::disallowed_types,
        reason = "T-21aem2e: not yet opened through jp_inquire"
    )]
    let selected = Select::new(&message, labels).prompt_with_writer(&mut writer)?;

    Ok(CONFLICT_ROWS
        .iter()
        .find(|(label, _)| *label == selected)
        .expect("selected label came from the list")
        .1)
}

/// Apply a conflict resolution: the run's (root, source), plus the `C` / `A`
/// store effects.
fn apply_conflict_choice(
    env: &TargetEnv<'_>,
    session: &Session,
    choice: ConflictChoice,
    active: ActiveWorkspace,
    cwd: Utf8PathBuf,
) -> Result<(Utf8PathBuf, RootSource)> {
    match choice {
        ConflictChoice::Current => Ok((cwd, RootSource::Cwd)),

        ConflictChoice::CurrentAndSelect => {
            let id = Id::load(cwd.join(DEFAULT_STORAGE_DIR)).and_then(std::result::Result::ok);

            if let Some(id) = id {
                if let Err(error) = env.store.record_selection(session, &id, &cwd, Utc::now()) {
                    warn!(%error, "Failed to record the workspace selection.");
                }
            } else {
                warn!(
                    root = %cwd,
                    "The current workspace has no readable ID; selection not recorded."
                );
            }

            Ok((cwd, RootSource::Cwd))
        }

        ConflictChoice::Active => {
            active_root(env, session, active).map(|root| (root, RootSource::SessionActive))
        }

        ConflictChoice::ActiveAndStick => {
            let root = active_root(env, session, active)?;

            if let Err(error) = env.store.set_sticky(session, true) {
                warn!(%error, "Failed to pin the session to its active workspace.");
            }

            Ok((root, RootSource::SessionActive))
        }

        ConflictChoice::Quit => {
            Err(cmd::Error::from("Aborted: quit without running the command.").into())
        }
    }
}

/// The ladder's last step: pick from every known workspace.
///
/// The choice resolves this run only.
/// Taking no session identity is the point: a fallback the user was never asked
/// to keep cannot quietly become the answer to every later run from the same
/// terminal.
fn picker(env: &TargetEnv<'_>) -> Result<(Utf8PathBuf, RootSource)> {
    let Some(selected) = workspace_target::pick_known_workspace(env, "Select a workspace")? else {
        return Err(no_workspace_error(env));
    };

    Ok((selected.root, RootSource::Picker))
}

/// The no-workspace error, with guidance matching how the run fell through:
/// non-interactive runs are pointed at `--workspace`, interactive runs reached
/// an empty picker and can only create one.
fn no_workspace_error(env: &TargetEnv<'_>) -> crate::error::Error {
    let jp_init = "jp init".bold().yellow();
    let workspace_flag = "--workspace <id|path>".bold().yellow();

    let message = if env.interactive {
        format!("Could not locate workspace. Use `{jp_init}` to create a new workspace.")
    } else {
        format!(
            "Could not locate workspace. Run from inside a workspace, pass `{workspace_flag}`, or \
             create one with `{jp_init}`."
        )
    };

    cmd::Error::from(message).into()
}

/// Whether two directory paths refer to the same location.
///
/// Canonicalizes both sides to tolerate symlinked spellings of the same
/// checkout, falling back to literal equality when either side cannot be
/// canonicalized.
fn same_dir(a: &Utf8Path, b: &Utf8Path) -> bool {
    if a == b {
        return true;
    }

    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests;
