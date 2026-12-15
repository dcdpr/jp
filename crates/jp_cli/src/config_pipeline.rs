//! Two-phase config loading pipeline.
//!
//! Config sources are loaded from disk once and cached.
//! The pipeline can then produce partial configs with or without the
//! per-conversation layer, ensuring correct precedence in both cases:
//!
//! - **Pre-resolution** (for `conversation.default_id`): `files + env + --cfg`
//! - **Final**: `files + env + conversation + --cfg`
//!
//! Command-specific CLI overrides (`apply_cli_config`) are applied by the
//! caller after each build — they're not part of the pipeline because they
//! depend on the specific command struct.
//!
//! A key no config field accepts is ignored wherever it is read, and collected
//! as an [`UnknownField`].
//! [`ConfigPipeline::check_unknown_fields`] holds the collected keys to the
//! `config.unknown_fields` settings: it fails on the ones those settings
//! reject, and returns the ones to name in an [`UnknownFieldNotices`].

use std::{
    env,
    path::{Path, PathBuf},
};

use camino::{Utf8Path, Utf8PathBuf};
use jp_config::{
    FillDefaults as _, PartialAppConfig, PartialConfig as _, PartialConfigDelta as _,
    assignment::KvAssignment,
    fs::{load_partial, user_global_config_dir},
    loader::PartialLoaderConfig,
    meta::PartialMetaConfig,
    unknown::{self, Source, UnknownField},
    util::{
        build, expand_braces, find_files_in_load_path, glob_files, is_glob_pattern, load_envs,
        load_loader_directives, load_partial_at_path, load_partial_at_path_recursive,
        load_partials_with_inheritance,
    },
};
use jp_printer::Printer;
use jp_storage::backend::FsStorageBackend;
use jp_workspace::{DEFAULT_STORAGE_DIR, Workspace};
use relative_path::RelativePath;
use serde_json::Value;
use tracing::{debug, error, warn};

use super::{CfgKeyword, KeyValueOrPath};
use crate::{
    error::{Error, Result},
    unknown_fields::UnknownFieldNotices,
};

/// The config override to record on a conversation, if it changes anything,
/// with the paths applying it removes.
///
/// `overrides` holds values to set, in the shape a config layer arrives in: an
/// appending list carries the elements to add rather than the whole list.
/// Whether it asks for anything `current` does not already have is decided by
/// merging the two and comparing, so an override naming a value already in
/// effect returns `None`.
///
/// `current` is the conversation's accumulated partial, not its resolved
/// config.
/// The two resolve identically, but the partial also carries each field's merge
/// metadata — its strategy, separator, and dedup mode — which decides what
/// the merge below produces.
/// Resolving the conversation first and re-deriving a partial from it discards
/// that metadata, and the merge is then computed under defaults the
/// conversation had already overridden.
///
/// The comparison is between resolved configs, so it does not rest on the
/// shapes two partials happen to hold: merging is not shape-preserving, and
/// whether it collapses a field stamped `replace` depends on which sibling
/// fields the override touches.
///
/// An override whose merged result does not resolve is returned rather than
/// dropped: its outcome cannot be compared, so it is not known to change
/// nothing.
///
/// One change this cannot see: an override that adjusts only a field's merge
/// metadata leaves every resolved value alone, so it compares equal and is
/// dropped.
/// Catching it would need the comparison to read the metadata itself, which no
/// two partials can be compared for — merging is not shape-preserving, so
/// equal metadata can sit in unequal shapes.
///
/// `[config]` is left out: it says how each run reads its own configuration,
/// and a conversation never supplies it (see
/// [`ConfigPipeline::partial_with_conversation`]).
/// An override setting only `[config]` therefore returns `None`.
///
/// The paths returned alongside are the ones merging the override removes.
/// Merging only ever adds, with one exception: a map the override stamps
/// `replace` keeps the keys it carries and drops the rest, and a key that is
/// gone cannot be spelled by a value that merges key by key.
/// The override is recorded as it stands — its merge semantics are the point
/// — and the paths travel beside it, so the layer that fills a conversation
/// from the config files knows not to put the dropped key back.
pub(crate) fn override_to_record(
    current: &PartialAppConfig,
    mut overrides: PartialAppConfig,
) -> Result<Option<(PartialAppConfig, Vec<String>)>> {
    overrides.config = PartialMetaConfig::default();

    let mut merged = current.clone();
    merged
        .merge(&(), overrides.clone())
        .map_err(jp_config::Error::from)?;

    // Only the paths are wanted: the values to record are the override as it
    // stands, not a diff of the state applying it produces.
    let mut unsets = Vec::new();
    drop(current.delta_with_unsets(merged.clone(), "", &mut unsets));

    let (Ok(before), Ok(after)) = (build(current.clone()), build(merged)) else {
        return Ok(Some((overrides, unsets)));
    };

    Ok((before != after).then_some((overrides, unsets)))
}

/// The error for `config` fields set where only one conversation is configured,
/// naming each field as its `--cfg` key.
///
/// `[config]` says how each run reads its own configuration, so a conversation
/// never stores it.
pub(crate) fn global_fields_message(config: &PartialMetaConfig) -> String {
    let mut paths = Vec::new();
    let value = serde_json::to_value(config).unwrap_or_default();
    leaf_paths("config", &value, &mut paths);

    let quoted: Vec<_> = paths.iter().map(|path| format!("\"{path}\"")).collect();
    if let [path] = quoted.as_slice() {
        return format!(
            "{path} is a global configuration field and cannot be embedded in a conversation"
        );
    }

    format!(
        "{} are global configuration fields and cannot be embedded in a conversation",
        quoted.join(", ")
    )
}

/// Push the dotted path of each value set in `value` onto `paths`.
fn leaf_paths(prefix: &str, value: &Value, paths: &mut Vec<String>) {
    match value {
        Value::Null => {}
        Value::Object(map) => {
            for (key, value) in map {
                leaf_paths(&format!("{prefix}.{key}"), value, paths);
            }
        }
        _ => paths.push(prefix.to_owned()),
    }
}

/// A config reset point encountered in the `--cfg` directive stream.
///
/// Reset points share one mechanism: discard the accumulated config state, then
/// layer a known state on top ([RFD 038]).
///
/// [RFD 038]: https://jp.computer/rfd/038
#[derive(Debug, Clone)]
pub(crate) enum ConfigReset {
    /// `--cfg=NONE`: reset to program defaults.
    Defaults,

    /// `--cfg=WORKSPACE`: reset to the workspace's fully-resolved config.
    ///
    /// Carries the workspace partial as it resolved at invocation time, so the
    /// reset is value-stable once persisted.
    Workspace(Box<PartialAppConfig>),
}

impl ConfigReset {
    /// The state this reset point returns the accumulated config to.
    ///
    /// Program defaults live in the empty partial (they are injected when a
    /// partial is finalized into an `AppConfig`), so `NONE` resets to the empty
    /// partial and `WORKSPACE` to the workspace partial.
    pub fn state(&self) -> PartialAppConfig {
        match self {
            Self::Defaults => PartialAppConfig::default(),
            Self::Workspace(workspace) => (**workspace).clone(),
        }
    }
}

/// The reset a continuing conversation must persist into its event stream.
///
/// Assembled by `resolve_config` when the `--cfg` list contains a reset
/// keyword; consumed by the query command, which appends the corresponding
/// `ConfigDelta` events ([RFD 038]):
///
/// 1. `Reset` (both keywords),
/// 2. `Apply(workspace partial)` (`WORKSPACE` only),
/// 3. `Apply(post)` (whatever the invocation layered on top of the reset point,
///    if anything).
///
/// The `post` partial is a partial-level diff from the reset point's state to
/// the invocation's final partial, so it captures post-keyword `--cfg`
/// directives and command CLI overrides without pinning program defaults.
/// It is diffed against the reset point rather than against the conversation's
/// current config: the `Reset` discards that state, so a diff from it would
/// leave out every field the reset is about to drop.
///
/// [RFD 038]: https://jp.computer/rfd/038
#[derive(Debug, Clone)]
pub(crate) struct ConfigResetEvents {
    /// The reset point itself.
    pub reset: ConfigReset,

    /// State layered on top of the reset point by this invocation.
    pub post: Box<PartialAppConfig>,
}

/// Presence of reserved `--cfg` keywords, detected by [`scan_cfg_keywords`].
#[derive(Debug, Clone, Copy, Default)]
struct CfgKeywords {
    /// An exact `NONE` value appears in the `--cfg` list.
    pub none: bool,

    /// An exact `WORKSPACE` value appears in the `--cfg` list.
    pub workspace: bool,
}

/// Pre-scan the `--cfg` list for reset keywords.
///
/// This runs in [`ConfigPipeline::new`] before any directive is processed:
/// `NONE` gates implicit config loading, and the `NONE`/`WORKSPACE` combination
/// is rejected independent of position — `NONE` skips the implicit-loading
/// step that `WORKSPACE` expands to, so combining them is internally
/// inconsistent.
fn scan_cfg_keywords(overrides: &[KeyValueOrPath]) -> Result<CfgKeywords> {
    let mut keywords = CfgKeywords::default();
    for field in overrides {
        match field {
            KeyValueOrPath::Keyword(CfgKeyword::None) => keywords.none = true,
            KeyValueOrPath::Keyword(CfgKeyword::Workspace) => keywords.workspace = true,
            _ => {}
        }
    }

    if keywords.none && keywords.workspace {
        return Err(Error::CliConfig(
            "--cfg=NONE and --cfg=WORKSPACE are mutually exclusive.".into(),
        ));
    }

    Ok(keywords)
}

/// A `--cfg` argument with file contents already resolved from disk.
///
/// File I/O happens once during [`resolve_cfg_args`], and the results are
/// reused for each build.
#[derive(Debug, Clone)]
enum ResolvedCfgArg {
    /// A key=value assignment (e.g. `--cfg conversation.default_id=last`).
    KeyValue(KvAssignment),

    /// One or more config entries loaded from a config file path.
    ///
    /// A single `--cfg` argument can resolve to multiple entries across search
    /// roots; they apply in root precedence order.
    Partials(Vec<CfgEntry>),

    /// A reset keyword (`NONE` or `WORKSPACE`).
    Reset(ConfigReset),
}

/// A config entry resolved from an explicit `--cfg` file argument.
#[derive(Debug, Clone)]
struct CfgEntry {
    /// The entry declares `loader.reset = "none"` in its own `[loader]`
    /// section.
    ///
    /// The declaration is read shallowly from the entry file itself —
    /// `[loader]` in a file reached through `extends` is ignored ([RFD 038]).
    ///
    /// [RFD 038]: https://jp.computer/rfd/038
    reset: bool,

    /// The entry's partial, resolved including its `extends` tree.
    partial: PartialAppConfig,
}

/// Load a `--cfg` file entry from `path`.
///
/// Combines the fully-resolved partial (including the `extends` tree) with the
/// loader directives read shallowly from the entry file's own `[loader]`
/// section.
/// Keys no field accepts are appended to `unknown`.
fn load_cfg_entry<P: AsRef<Path>>(
    path: P,
    unknown: &mut Vec<UnknownField>,
) -> Result<Option<CfgEntry>> {
    let path = path.as_ref();
    let Some(mut partial) = load_partial_at_path(path, unknown)? else {
        return Ok(None);
    };

    let reset = load_loader_directives(path)?.reset.is_some();

    // Loader metadata is load-time-only ([RFD 038]): its effect is captured
    // in `reset`, and the section itself (which here may also carry values
    // merged in from `extends`-reached files) must not travel past the
    // pipeline into resolved or persisted state.
    partial.loader = PartialLoaderConfig::default();

    Ok(Some(CfgEntry { reset, partial }))
}

/// Resolve a `--cfg` path relative to the current directory.
///
/// Returns the path itself when it exists on disk, or every file matching it as
/// a glob pattern.
/// Returns an empty list if the path does not exist and is not a glob pattern.
fn resolve_direct_cfg_files(path: &Utf8Path) -> Result<Vec<PathBuf>> {
    if path.exists() {
        return Ok(vec![path.into()]);
    }

    if !is_glob_pattern(path.as_str()) {
        return Ok(vec![]);
    }

    Ok(glob_files(path.as_str())?)
}

/// Config sources loaded once from disk, reusable for multiple builds.
///
/// Owns the static config layers (files, env vars, `--cfg` args).
/// The per-conversation layer and command-specific CLI overrides are provided
/// at build time by the caller.
pub(crate) struct ConfigPipeline {
    /// Files + inheritance + env vars, merged into a single partial.
    base: PartialAppConfig,

    /// `--cfg` args resolved from disk (files loaded, paths searched).
    cfg_args: Vec<ResolvedCfgArg>,

    /// Keys no field accepts, as the config files, the environment, and the
    /// files `--cfg` names wrote them.
    ///
    /// A `--cfg KEY=VALUE` assignment is not in here: its key is only found
    /// when the assignment is applied (see [`Self::check_unknown_fields`]).
    unknown: Vec<UnknownField>,
}

impl ConfigPipeline {
    /// Build a pipeline from the workspace and CLI `--cfg` overrides.
    ///
    /// This is the only place where config files and `--cfg` file args are read
    /// from disk, and it owns the implicit-loading decision ([RFD 038]): the
    /// `--cfg` list is pre-scanned for reset keywords (rejecting the mutually
    /// exclusive `NONE`/`WORKSPACE` combination), and `load_base` — providing
    /// the files + inheritance + env layer — is invoked only when no `NONE`
    /// keyword is present.
    /// The gate is decided before any config file I/O, which is what keeps
    /// `NONE` usable as an escape hatch when implicit config is broken.
    ///
    /// `load_base` appends the keys no field accepts to the list it is handed;
    /// [`Self::check_unknown_fields`] decides what becomes of them.
    ///
    /// [RFD 038]: https://jp.computer/rfd/038
    pub fn new(
        overrides: &[KeyValueOrPath],
        workspace: Option<&Workspace>,
        fs: Option<&FsStorageBackend>,
        load_base: impl FnOnce(&mut Vec<UnknownField>) -> Result<PartialAppConfig>,
    ) -> Result<Self> {
        let keywords = scan_cfg_keywords(overrides)?;
        let mut unknown = Vec::new();

        // `NONE` gate: skip implicit loading entirely and start from program
        // defaults (the empty partial; defaults are injected when the partial
        // is finalized into an `AppConfig`).
        let mut base = if keywords.none {
            PartialAppConfig::default()
        } else {
            load_base(&mut unknown)?
        };

        // `[loader]` steers how an explicit `--cfg` entry is loaded; in
        // implicitly-loaded config it has no effect, and it must not linger
        // in the base state that `WORKSPACE` resets capture and new
        // conversations persist ([RFD 038]).
        base.loader = PartialLoaderConfig::default();

        let cfg_args = resolve_cfg_args(overrides, &base, workspace, fs, &mut unknown)?;
        Ok(Self {
            base,
            cfg_args,
            unknown,
        })
    }

    /// Apply the `config.unknown_fields` settings to the keys this invocation
    /// wrote that no field accepts.
    ///
    /// Covers the config files, `JP_CFG_*` variables, and `--cfg`.
    /// The settings are read from those same layers, so a conversation's stored
    /// config neither supplies them nor is checked by them.
    ///
    /// Returns the fields to notify the user about.
    ///
    /// # Errors
    ///
    /// Returns an error naming the rejected fields, or any error applying the
    /// `--cfg` arguments raises.
    pub fn check_unknown_fields(&self) -> Result<Vec<UnknownField>> {
        let mut unknown = self.unknown.clone();
        let partial = apply_cfg_args(self.base.clone(), &self.cfg_args, &mut unknown)?;

        check_unknown_fields(&partial, unknown)
    }

    /// The files + inheritance + env layer, without `--cfg` or any
    /// per-conversation overlay.
    ///
    /// This is the state `--cfg=WORKSPACE` resets to: what the workspace is
    /// configured to do, independent of how any one command was invoked.
    /// Empty when `--cfg=NONE` suppressed implicit loading.
    pub const fn base(&self) -> &PartialAppConfig {
        &self.base
    }

    /// Build a partial with `--cfg` applied on top of the base.
    ///
    /// No per-conversation layer.
    /// Used for pre-resolution reads like `conversation.default_id`.
    pub fn partial_without_conversation(&self) -> Result<PartialAppConfig> {
        apply_cfg_args(self.base.clone(), &self.cfg_args, &mut Vec::new())
    }

    /// Build a partial with the per-conversation layer sandwiched between the
    /// base and `--cfg`, maintaining correct precedence: `files + env <
    /// conversation < --cfg`.
    ///
    /// The conversation layer fills from the base rather than merging into it.
    /// It is a resolved snapshot of a configuration, not a contribution to one:
    /// it already reflects every merge that produced it, so running those
    /// merges a second time against the layer they came from doubles an
    /// appending list.
    /// Filling gives the conversation every field it carries and takes from the
    /// base only what it does not, which is what the snapshot already meant for
    /// every field that merges by replacement.
    ///
    /// `unsets` carries the conversation's explicitly cleared paths.
    /// These are cleared after filling so the base cannot restore them.
    /// `--cfg` merges on top and can set them again.
    pub fn partial_with_conversation(
        &self,
        conversation: PartialAppConfig,
        unsets: &[String],
    ) -> Result<PartialAppConfig> {
        let mut partial = conversation.fill_from(self.base.clone());
        if !unsets.is_empty() {
            debug!(
                ?unsets,
                "Conversation clears suppressing base-layer values."
            );
        }
        for path in unsets {
            if let Err(error) = partial.unset(path) {
                warn!(%path, %error, "Ignoring a config delta unset for an unknown field.");
            }
        }

        // `[config]` says how this invocation's own layers are read. The copy a
        // conversation stored described the invocation that created it.
        partial.config = self.base.config.clone();

        apply_cfg_args(partial, &self.cfg_args, &mut Vec::new())
    }

    /// The effective reset point of this invocation, if any.
    ///
    /// A reset discards everything accumulated before it, so only the last
    /// reset point in the directive stream is effective.
    ///
    /// Reset points come from the `NONE`/`WORKSPACE` keywords and from file
    /// entries declaring `loader.reset = "none"` — the latter is the
    /// entry-local equivalent of `--cfg=NONE` immediately before the entry, so
    /// it maps to a reset to program defaults ([RFD 038]).
    pub fn config_reset(&self) -> Option<ConfigReset> {
        self.cfg_args.iter().rev().find_map(|arg| match arg {
            ResolvedCfgArg::Reset(reset) => Some(reset.clone()),
            ResolvedCfgArg::Partials(entries) if entries.iter().any(|e| e.reset) => {
                Some(ConfigReset::Defaults)
            }
            _ => None,
        })
    }
}

/// The roots a `--cfg <name>` lookup searches, in precedence order (lowest
/// first):
///
/// 1. User-global: `$XDG_CONFIG_HOME/jp/config/`
/// 2. Workspace: `<workspace_root>/`
/// 3. User-workspace: `$XDG_DATA_HOME/jp/workspace/<name>-<id>/config/`
///
/// Every `config_load_paths` entry is resolved against each of these ([RFD
/// 035]), so anything reporting on the search space has to produce the same
/// three paths as the lookup itself.
///
/// The home directory is read here rather than taken by parameter: it exists
/// only to expand a `~` in `JP_GLOBAL_CONFIG_DIR`, and a caller passing `None`
/// loses that override without saying so.
///
/// [RFD 035]: https://jp.computer/rfd/035
pub(crate) fn config_search_roots(
    workspace: Option<&Workspace>,
    fs: Option<&FsStorageBackend>,
) -> Vec<Utf8PathBuf> {
    let home = std::env::home_dir().and_then(|p| Utf8PathBuf::from_path_buf(p).ok());
    let mut roots = Vec::new();

    if let Some(global_dir) = user_global_config_dir(home.as_deref()) {
        roots.push(global_dir.join("config"));
    }
    if let Some(workspace) = workspace {
        roots.push(workspace.root().to_owned());
    }
    if let Some(path) = fs.and_then(|f| f.user_storage_with_path(RelativePath::new("config"))) {
        roots.push(path);
    }

    roots
}

/// Load the base partial config from files and environment variables.
///
/// This produces the `files + inheritance + env` layer that serves as input to
/// [`ConfigPipeline`].
/// No `--cfg` args or per-conversation config.
///
/// `cwd` is the bootstrap-resolved invocation directory for the `.jp.toml`
/// chain ([`ExecutionContext::config_cwd`]): the launch cwd, or the workspace
/// root when JP operates on a workspace other than the launch cwd's own (RFD
/// 087).
///
/// Keys no field accepts are ignored and appended to `unknown`, for the caller
/// to hold to `config.unknown_fields`.
///
/// See: <https://jp.computer/configuration>
///
/// [`ExecutionContext::config_cwd`]: crate::bootstrap::ExecutionContext::config_cwd
pub(crate) fn load_base_partial(
    fs: Option<&FsStorageBackend>,
    cwd: Utf8PathBuf,
    unknown: &mut Vec<UnknownField>,
) -> Result<PartialAppConfig> {
    let partials = load_partial_configs_from_files(fs, Some(cwd), unknown)?;
    let partial = load_partials_with_inheritance(partials)?;

    load_envs(partial, unknown).map_err(|error| Error::CliConfig(error.to_string()))
}

/// Load the configuration that holds outside any workspace: the user-global
/// config file, `JP_CFG_*` environment variables, and the `--cfg` arguments
/// `cfg` carries.
///
/// A key no field accepts is held to `config.unknown_fields`: refused, named in
/// a notice on `printer`, or ignored.
pub(crate) fn load_user_global_partial(
    cfg: &[KeyValueOrPath],
    printer: &Printer,
) -> Result<PartialAppConfig> {
    let mut unknown = Vec::new();

    let partials = load_partial_configs_from_files(None, None, &mut unknown)?;
    let partial = load_partials_with_inheritance(partials)?;
    let partial =
        load_envs(partial, &mut unknown).map_err(|error| Error::CliConfig(error.to_string()))?;
    let partial = build_partial_over(partial, cfg, None, None, &mut unknown)?;

    let notify = check_unknown_fields(&partial, unknown)?;
    let notices = UnknownFieldNotices::default();
    notices.notify(printer, &notify);
    if let Some(overrides) = &partial.config.unknown_fields.overrides {
        notices.notify_overrides(printer, overrides);
    }

    Ok(partial)
}

fn load_partial_configs_from_files(
    fs: Option<&FsStorageBackend>,
    cwd: Option<Utf8PathBuf>,
    unknown: &mut Vec<UnknownField>,
) -> Result<Vec<PartialAppConfig>> {
    let config_path = RelativePath::new("config.toml");
    let mut partials = vec![];

    // Load the user-global config file (see RFD D20).
    let home = env::home_dir().and_then(|p| Utf8PathBuf::from_path_buf(p).ok());
    if let Some(user_global_config) = user_global_config_dir(home.as_deref())
        .and_then(|p| load_partial_at_path(p.join("config.toml"), unknown).transpose())
        .transpose()?
    {
        partials.push(user_global_config);
    }

    // Load `$WORKSPACE_ROOT/.jp/config.{toml,json,yaml}`.
    if let Some(workspace_config) = fs
        .map(|f| f.root_with_path(config_path))
        .and_then(|p| load_partial_at_path(p, unknown).transpose())
        .transpose()?
    {
        partials.push(workspace_config);
    }

    // Load `$CWD/.jp.{toml,json,yaml}`, recursing up the directory tree until
    // either the root of the workspace, or filesystem is reached.
    if let Some(cwd_config) = cwd
        .and_then(|cwd| {
            load_partial_at_path_recursive(
                cwd.join(".jp.toml"),
                Workspace::find_root(cwd, DEFAULT_STORAGE_DIR).as_deref(),
                unknown,
            )
            .transpose()
        })
        .transpose()?
    {
        partials.push(cwd_config);
    }

    // Load `$XDG_DATA_HOME/jp/workspace/<name>-<id>/config.{toml,json,yaml}`.
    if let Some(user_workspace_config) = fs
        .and_then(|f| f.user_storage_with_path(config_path))
        .and_then(|p| load_partial_at_path(p, unknown).transpose())
        .transpose()?
    {
        partials.push(user_workspace_config);
    }

    Ok(partials)
}

/// Apply the `config.unknown_fields` settings `partial` carries to `unknown`.
///
/// Returns the fields to notify the user about.
///
/// # Errors
///
/// Returns an error naming the rejected fields.
pub(crate) fn check_unknown_fields(
    partial: &PartialAppConfig,
    unknown: Vec<UnknownField>,
) -> Result<Vec<UnknownField>> {
    Ok(unknown::check(unknown, &partial.config.unknown_fields)?)
}

/// Resolve `--cfg` arguments into their in-memory representations.
///
/// File paths are searched and loaded from disk here, exactly once.
/// Key-value assignments are stored as-is.
/// Keys no field accepts in a loaded file are appended to `unknown`.
fn resolve_cfg_args(
    overrides: &[KeyValueOrPath],
    base: &PartialAppConfig,
    workspace: Option<&Workspace>,
    fs: Option<&FsStorageBackend>,
    unknown: &mut Vec<UnknownField>,
) -> Result<Vec<ResolvedCfgArg>> {
    let mut resolved = Vec::with_capacity(overrides.len());

    // A `NONE` keyword positionally discards everything before it, so the
    // directive loop skips processing pre-`NONE` values entirely: their
    // file-load and merge effects are not executed ([RFD 038]).
    // This keeps `NONE` usable as an escape hatch even when an earlier `--cfg`
    // value references a broken or missing file.
    //
    // `WORKSPACE` gets no such exemption: pre-`WORKSPACE` values are processed
    // normally (a missing file still errors), and their contribution is
    // discarded by the reset during the merge.
    //
    // [RFD 038]: https://jp.computer/rfd/038
    let skip_until = overrides
        .iter()
        .rposition(|f| matches!(f, KeyValueOrPath::Keyword(CfgKeyword::None)))
        .unwrap_or_default();

    for field in &overrides[skip_until..] {
        match field {
            KeyValueOrPath::Path(path) => {
                for path in expand_cfg_path_braces(path) {
                    resolved.extend(resolve_cfg_path(&path, base, workspace, fs, unknown)?);
                }
            }
            KeyValueOrPath::KeyValue(kv) => {
                resolved.push(ResolvedCfgArg::KeyValue(kv.clone()));
            }
            KeyValueOrPath::Keyword(CfgKeyword::None) => {
                resolved.push(ResolvedCfgArg::Reset(ConfigReset::Defaults));
            }
            KeyValueOrPath::Keyword(CfgKeyword::Workspace) => {
                // `base` is the workspace's fully-resolved config: when
                // `WORKSPACE` appears, the `NONE` gate is off (the keywords
                // are mutually exclusive), so implicit loading ran.
                resolved.push(ResolvedCfgArg::Reset(ConfigReset::Workspace(Box::new(
                    base.clone(),
                ))));
            }
        }
    }

    Ok(resolved)
}

/// Expand brace alternatives in a `--cfg` path in written order.
///
/// Returns the path literally when it already exists on disk.
fn expand_cfg_path_braces(path: &Utf8Path) -> Vec<Utf8PathBuf> {
    if path.exists() {
        return vec![path.to_owned()];
    }

    expand_braces(path.as_str())
        .into_iter()
        .map(Utf8PathBuf::from)
        .collect()
}

/// Load the config files matched by a single `--cfg` path.
///
/// Checks relative to the current directory first, then each
/// `config_load_paths` entry in every search root.
/// Within a single root, the first load path that produces a match wins; across
/// roots, all matches are collected for merging.
///
/// Returns `None` when matched files yield no config entry.
///
/// # Errors
///
/// Returns [`Error::MissingConfigFile`] when no file matches, or propagates any
/// error from loading a matched file.
fn resolve_cfg_path(
    path: &Utf8Path,
    base: &PartialAppConfig,
    workspace: Option<&Workspace>,
    fs: Option<&FsStorageBackend>,
    unknown: &mut Vec<UnknownField>,
) -> Result<Option<ResolvedCfgArg>> {
    let direct = resolve_direct_cfg_files(path)?;
    if !direct.is_empty() {
        let mut entries = Vec::new();
        for file in direct {
            entries.extend(load_cfg_entry(file, unknown)?);
        }
        return Ok((!entries.is_empty()).then_some(ResolvedCfgArg::Partials(entries)));
    }

    let mut matches: Vec<CfgEntry> = Vec::new();
    let mut searched: Vec<Utf8PathBuf> = Vec::new();

    for root in &config_search_roots(workspace, fs) {
        for load_path in &load_paths_in_root(base, root) {
            searched.push(load_path.clone());

            debug!(
                path = path.as_str(),
                load_path = load_path.as_str(),
                root = root.as_str(),
                "Trying to load partial from config load path"
            );

            let files = find_files_in_load_path(&path, load_path)?;
            if files.is_empty() {
                continue;
            }

            for file in files {
                matches.extend(load_cfg_entry(file, unknown)?);
            }

            break; // first match within this root
        }
    }

    if matches.is_empty() {
        return Err(Error::MissingConfigFile {
            path: path.to_owned(),
            searched,
        });
    }

    Ok(Some(ResolvedCfgArg::Partials(matches)))
}

/// The `config_load_paths` entries of `base`, resolved against `root`.
///
/// An entry that does not resolve to a UTF-8 path is logged and skipped.
fn load_paths_in_root(base: &PartialAppConfig, root: &Utf8Path) -> Vec<Utf8PathBuf> {
    base.config_load_paths
        .iter()
        .flat_map(|paths| paths.iter())
        .filter_map(|p| {
            Utf8PathBuf::try_from(p.to_path(root))
                .inspect_err(|e| {
                    error!(
                        path = p.to_string(),
                        error = e.to_string(),
                        "Not a valid UTF-8 path"
                    );
                })
                .ok()
        })
        .collect()
}

/// Apply pre-resolved `--cfg` args onto a partial config.
/// Pure in-memory merge.
///
/// A key-value assignment naming a key no field accepts is skipped, and the key
/// appended to `unknown`.
fn apply_cfg_args(
    mut partial: PartialAppConfig,
    args: &[ResolvedCfgArg],
    unknown: &mut Vec<UnknownField>,
) -> Result<PartialAppConfig> {
    for arg in args {
        match arg {
            ResolvedCfgArg::KeyValue(kv) => {
                // Assignment errors keep the offending value and the reason
                // in their source chain; the outermost error is only a
                // category (`parse error`).
                partial
                    .assign_from(kv.clone(), &Source::Cfg, unknown)
                    .map_err(|e| Error::CliConfig(crate::error::error_chain(e.as_ref())))?;
            }
            ResolvedCfgArg::Partials(entries) => {
                for entry in entries {
                    if entry.reset {
                        // Entry-local reset ([RFD 038]): equivalent to
                        // `--cfg=NONE` immediately before this entry.
                        // Discards the accumulated state — including earlier
                        // entries resolved from the same argument.
                        partial = PartialAppConfig::default();
                    }
                    partial = load_partial(partial, entry.partial.clone())?;
                }
            }
            ResolvedCfgArg::Reset(reset) => {
                // Reset-then-layer: discard the accumulated state (including
                // the base and per-conversation layers), restart from the
                // reset point's state, and let subsequent args layer on top.
                partial = reset.state();
            }
        }
    }

    // Defensive cleanup: loader metadata must not leak into resolved or
    // persisted state ([RFD 038]). No route writes it here today —
    // a `loader.*` assignment is refused (see
    // `loader_assignment_is_rejected`), and file entries strip their own
    // `[loader]` section at load time in `load_cfg_entry` — so this strip
    // only guards future routes that forget to.
    partial.loader = PartialLoaderConfig::default();

    Ok(partial)
}

/// Build a [`PartialAppConfig`] from raw `--cfg` arguments, using the same
/// search-path resolution as the config pipeline.
///
/// Used by `config set` to persist `--cfg` values to a file or conversation.
/// Keys no field accepts are left out of the result and appended to `unknown`.
pub(crate) fn build_partial_from_cfg_args(
    args: &[KeyValueOrPath],
    base: &PartialAppConfig,
    workspace: Option<&Workspace>,
    fs: Option<&FsStorageBackend>,
    unknown: &mut Vec<UnknownField>,
) -> Result<PartialAppConfig> {
    if args.is_empty() {
        return Err(Error::CliConfig(
            "No configuration values to set. Use `--cfg` to specify values.".into(),
        ));
    }

    // Reset keywords describe a state transition in a conversation's config
    // stream; they have no meaning as a value to persist.
    if args.iter().any(|a| matches!(a, KeyValueOrPath::Keyword(_))) {
        return Err(Error::CliConfig(
            "--cfg reset keywords (NONE, WORKSPACE) are not supported here.".into(),
        ));
    }

    let resolved = resolve_cfg_args(args, base, workspace, fs, unknown)?;
    apply_cfg_args(PartialAppConfig::empty(), &resolved, unknown)
}

/// Layer raw `--cfg` arguments over a partial, keeping what the base already
/// says.
///
/// The same resolution [`build_partial_from_cfg_args`] does, applied onto
/// `base` rather than onto nothing.
/// That distinction is the whole difference between "what did these arguments
/// ask for" and "what does this configuration look like once they are applied".
///
/// Unlike that function, no arguments is not an error: layering nothing over a
/// configuration leaves the configuration.
///
/// Keys no field accepts are skipped and appended to `unknown`.
pub(crate) fn build_partial_over(
    base: PartialAppConfig,
    args: &[KeyValueOrPath],
    workspace: Option<&Workspace>,
    fs: Option<&FsStorageBackend>,
    unknown: &mut Vec<UnknownField>,
) -> Result<PartialAppConfig> {
    let resolved = resolve_cfg_args(args, &base, workspace, fs, unknown)?;
    apply_cfg_args(base, &resolved, unknown)
}

#[cfg(test)]
#[path = "config_pipeline_tests.rs"]
mod tests;
