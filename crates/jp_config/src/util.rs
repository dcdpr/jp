//! Configuration utilities.

use std::{
    collections::HashMap,
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};

use camino::Utf8Path;
use glob::{Pattern, glob};
use relative_path::RelativePath;
use schematic::{
    ConfigError, ConfigLoader, JsonFormat, PartialConfig as _, Source as FileSource, SourceFormat,
    TomlFormat, YamlFormat, helpers::strip_bom,
};
use serde_json::Value;
use tracing::{debug, error, info, trace, warn};

use crate::{
    AppConfig, BoxedError, PartialAppConfig,
    error::Error,
    fs::CONFIG_FILE_EXTENSIONS,
    loader::PartialLoaderConfig,
    types::extending_path::ExtendingRelativePath,
    unknown::{Source, UnknownField, unknown_fields},
};

/// Maximum `extends` recursion depth.
///
/// The ancestor-stack cycle check is the primary defense against runaway
/// recursion; this cap is a belt-and-braces safety net for the unlikely case
/// where path canonicalization fails and lets two logically identical paths
/// compare unequal.
const MAX_EXTENDS_DEPTH: u8 = u8::MAX;

/// DFS ancestor stack used to detect `extends` cycles and enforce a depth cap.
///
/// Each nested file load pushes its canonicalized path before recursing into
/// the file's `extends`, and pops on return.
/// Re-entry into a file already on the stack is a cycle; hitting `max_depth` is
/// a (defensive) overflow.
struct ExtendsStack {
    /// Canonicalized paths currently being loaded, outermost first.
    ancestors: Vec<PathBuf>,
    /// Hard cap on nesting depth.
    max_depth: u8,
}

impl ExtendsStack {
    /// Create an empty stack with the given depth cap.
    const fn new(max_depth: u8) -> Self {
        Self {
            ancestors: Vec::new(),
            max_depth,
        }
    }

    /// Push `canonical` onto the stack after checking for cycles and depth.
    ///
    /// Returns [`Error::ExtendsCycle`] if `canonical` is already on the stack,
    /// or [`Error::ExtendsDepthExceeded`] if pushing would exceed `max_depth`.
    fn try_push(&mut self, canonical: PathBuf) -> Result<(), Error> {
        if self.ancestors.iter().any(|p| p == &canonical) {
            let mut chain = self.ancestors.clone();
            chain.push(canonical);
            return Err(Error::ExtendsCycle { chain });
        }

        if self.ancestors.len() >= self.max_depth as usize {
            let mut chain = self.ancestors.clone();
            chain.push(canonical);
            return Err(Error::ExtendsDepthExceeded {
                limit: self.max_depth,
                chain,
            });
        }

        self.ancestors.push(canonical);
        Ok(())
    }

    /// Pop the top of the stack, unwinding one level of recursion.
    fn pop(&mut self) {
        self.ancestors.pop();
    }
}

/// Load multiple partial configurations, starting with the first.
/// Later partials override earlier ones, until one of the partials disables
/// inheritance.
///
/// # Errors
///
/// Returns an error if merging the partials fails, which returns a
/// [`schematic::MergeError`].
pub fn load_partials_with_inheritance(
    partials: Vec<PartialAppConfig>,
) -> Result<PartialAppConfig, Error> {
    // Start with an empty partial.
    let mut partial = PartialAppConfig::empty();

    // Apply all partials in reverse order (most general to most specific),
    // until we find a partial that has `inherit = false`.
    for p in partials {
        if partial.inherit.is_some_and(|v| !v) {
            break;
        }

        partial.merge(&(), p)?;
    }

    Ok(partial)
}

/// Load environment variables into a partial configuration.
///
/// A variable naming a key no field accepts is skipped and appended to
/// `unknown`.
///
/// # Errors
///
/// Returns an error if merging the partials fails, which returns a
/// [`schematic::MergeError`].
pub fn load_envs(
    mut base: PartialAppConfig,
    unknown: &mut Vec<UnknownField>,
) -> Result<PartialAppConfig, BoxedError> {
    trace!("Loading environment variable configuration.");
    let envs = PartialAppConfig::from_envs(unknown)?;
    base.merge(&(), envs)?;

    Ok(base)
}

/// Tries to find a configuration file in a load path.
pub fn find_file_in_load_path(
    segment: &dyn AsRef<Path>,
    load_path: &dyn AsRef<Path>,
) -> Option<PathBuf> {
    let segment = segment.as_ref();

    // Segment has to be relative to a load path.
    if segment.has_root() {
        return None;
    }

    let path = resolve_config_file(&load_path.as_ref().join(segment))?;
    info!(path = %path.display(), "Found configuration file in load path.");
    Some(path)
}

/// Find all configuration files matching `segment` within `load_path`.
///
/// When `segment` is a glob pattern (for example, `ssh/*.toml`), returns every
/// matching file in alphabetical order without inferring file extensions.
/// Only `segment` is treated as a pattern; glob characters in `load_path` are
/// matched literally.
/// Non-glob segments resolve at most one file via [`find_file_in_load_path`].
///
/// # Errors
///
/// Returns an error if `segment` is not a valid glob pattern.
pub fn find_files_in_load_path(
    segment: &dyn AsRef<Path>,
    load_path: &dyn AsRef<Path>,
) -> Result<Vec<PathBuf>, Error> {
    let segment = segment.as_ref();
    let Some(segment_str) = segment.to_str().filter(|s| is_glob_pattern(s)) else {
        return Ok(find_file_in_load_path(&segment, load_path)
            .into_iter()
            .collect());
    };

    // Segment has to be relative to a load path.
    if segment.has_root() {
        return Ok(vec![]);
    }

    let Some(load_path) = load_path.as_ref().to_str() else {
        return Ok(vec![]);
    };

    let pattern = Path::new(&Pattern::escape(load_path)).join(segment_str);
    let Some(pattern) = pattern.to_str() else {
        return Ok(vec![]);
    };

    glob_files(pattern)
}

/// Expand shell-style brace alternations in `pattern`.
///
/// Each `{a,b}` group expands to one string per alternative in written order:
/// `.foo/{run,copy}.toml` expands to `.foo/run.toml`, then `.foo/copy.toml`.
/// Groups may nest or repeat, and an alternative may be empty (`cfg{,.local}`).
/// Braces without a top-level comma, unbalanced braces, and braces inside a
/// glob character class (`[{]`) are treated as literal text.
/// Glob characters are preserved unchanged for the caller to match.
#[must_use]
pub fn expand_braces(pattern: &str) -> Vec<String> {
    let Some((open, commas, close)) = find_alternation(pattern.as_bytes()) else {
        return vec![pattern.to_owned()];
    };

    let prefix = &pattern[..open];
    let suffix = &pattern[close + 1..];

    let mut bounds = Vec::with_capacity(commas.len() + 2);
    bounds.push(open);
    bounds.extend(commas);
    bounds.push(close);

    bounds
        .windows(2)
        .flat_map(|w| expand_braces(&format!("{prefix}{}{suffix}", &pattern[w[0] + 1..w[1]])))
        .collect()
}

/// Find the first brace alternation in `bytes`.
///
/// Returns the byte offsets of its opening `{`, top-level commas, and closing
/// `}`.
/// Because all three delimiters are ASCII, every returned offset is a valid
/// UTF-8 `char` boundary.
fn find_alternation(bytes: &[u8]) -> Option<(usize, Vec<usize>, usize)> {
    let mut idx = 0;
    while idx < bytes.len() {
        match bytes[idx] {
            b'[' => idx = skip_char_class(bytes, idx),
            b'{' => match alternation_at(bytes, idx) {
                Some(found) => return Some(found),
                None => idx += 1,
            },
            _ => idx += 1,
        }
    }

    None
}

/// Return the byte offsets `(open, commas, close)` for the brace alternation
/// starting at `open`, or `None` if it is unclosed or has no top-level comma.
fn alternation_at(bytes: &[u8], open: usize) -> Option<(usize, Vec<usize>, usize)> {
    let mut depth = 0_usize;
    let mut commas = vec![];
    let mut idx = open;
    while idx < bytes.len() {
        match bytes[idx] {
            b'[' => {
                idx = skip_char_class(bytes, idx);
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return (!commas.is_empty()).then_some((open, commas, idx));
                }
            }
            b',' if depth == 1 => commas.push(idx),
            _ => {}
        }
        idx += 1;
    }

    None
}

/// Return the byte offset just past the glob character class starting at
/// `open`.
///
/// If the class is unclosed, treats `[` as literal and returns `open + 1`.
/// A `]` immediately after `[` or `[!` is part of the class, matching `glob`'s
/// parsing rules.
fn skip_char_class(bytes: &[u8], open: usize) -> usize {
    let mut idx = open + 1;
    if bytes.get(idx) == Some(&b'!') {
        idx += 1;
    }
    if bytes.get(idx) == Some(&b']') {
        idx += 1;
    }

    bytes[idx..]
        .iter()
        .position(|&b| b == b']')
        .map_or(open + 1, |end| idx + end + 1)
}

/// Return `true` if `path` contains a glob metacharacter (`*`, `?`, or `[`).
#[must_use]
pub fn is_glob_pattern(path: &str) -> bool {
    path.contains(['*', '?', '['])
}

/// Return all files matching the glob `pattern`, sorted by path.
///
/// Paths are compared component by component, so under `**` a nested
/// `team/profiles/a.toml` sorts before `z.toml`.
///
/// Directories are skipped.
/// Unreadable entries are logged as errors and skipped.
/// Returns an empty list if no files match.
///
/// # Errors
///
/// Returns an error if `pattern` is not a valid glob pattern.
pub fn glob_files(pattern: &str) -> Result<Vec<PathBuf>, Error> {
    let mut files = vec![];
    for entry in glob(pattern)? {
        match entry {
            Ok(path) if path.is_file() => files.push(path),
            Ok(_) => {}
            Err(error) => error!(pattern, error = %error, "Unable to read glob pattern"),
        }
    }

    // `glob` sorts each directory's entries, but yields a directory's matches
    // before those of its subdirectories, so a `**` pattern comes back out of
    // order.
    files.sort();
    files.dedup();

    Ok(files)
}

/// Resolve `base` to a configuration file on disk.
///
/// Three passes, in order: `base` as given, then each supported extension
/// appended to it, then each substituted for the extension `base` already
/// carries.
///
/// Appending before substituting is what lets a dotted name find itself.
/// `review.v2` names `review.v2.toml`, and substituting first hands back the
/// `review.toml` sitting next to it, a different file.
/// Substitution still runs last, so a name written with an extension that
/// matches no file (`persona/dev.yaml` where only `persona/dev.toml` exists)
/// keeps resolving.
fn resolve_config_file(base: &Path) -> Option<PathBuf> {
    if base.is_file() {
        return Some(base.to_path_buf());
    }

    for ext in CONFIG_FILE_EXTENSIONS {
        let mut candidate = base.as_os_str().to_os_string();
        candidate.push(".");
        candidate.push(ext);

        let candidate = PathBuf::from(candidate);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    // Nothing to substitute into: with no extension on `base`, the pass below
    // would repeat the one above.
    base.extension()?;

    for ext in CONFIG_FILE_EXTENSIONS {
        let candidate = base.with_extension(ext);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    None
}

/// List every segment [`find_file_in_load_path`] can resolve within a load
/// path.
///
/// The inverse of that lookup: instead of asking where one name lives, this
/// walks the load path and reports every configuration file as the segment that
/// selects it, the path relative to `load_path` without its extension.
/// Directories are part of that segment, so `<load_path>/skill/rfd.toml` is
/// reported as `skill/rfd`, and passing that back to `--cfg` finds the same
/// file.
///
/// Segments are sorted, and a load path that does not exist yields nothing
/// rather than an error: an absent directory is a load path with nothing in it.
pub fn list_configs_in_load_path(load_path: &dyn AsRef<Path>) -> Vec<String> {
    let root = load_path.as_ref();
    let mut segments = Vec::new();

    collect_config_segments(root, root, &mut segments);
    segments.sort();
    segments.dedup();
    segments
}

/// Recurse `dir`, pushing each configuration file's segment relative to `root`.
///
/// A directory that cannot be read is skipped with a warning rather than
/// failing the walk: one unreadable load path should not cost the caller the
/// listings of the others.
fn collect_config_segments(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            warn!(
                dir = %dir.display(),
                error = %error,
                "Could not list a configuration load path; skipping it."
            );
            return;
        }
    };

    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warn!(
                    dir = %dir.display(),
                    error = %error,
                    "Could not read a configuration load path entry; skipping it."
                );
                continue;
            }
        };

        let path = entry.path();

        if path.is_dir() {
            collect_config_segments(root, &path, out);
            continue;
        }

        let is_config = path
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|ext| CONFIG_FILE_EXTENSIONS.contains(&ext));

        if !is_config {
            continue;
        }

        let Ok(relative) = path.strip_prefix(root) else {
            continue;
        };

        if let Some(segment) = config_segment(&relative.with_extension("")) {
            out.push(segment);
        }
    }
}

/// Join `relative`'s components with `/`, the separator a segment uses on every
/// platform.
///
/// Joining components rather than rewriting separators leaves a `\` that
/// belongs to a Unix file name intact.
/// `None` if any component is not valid UTF-8: a name that does not survive the
/// round trip could not have been typed as a `--cfg` argument either, so
/// dropping it loses nothing selectable.
fn config_segment(relative: &Path) -> Option<String> {
    relative
        .components()
        .map(|component| component.as_os_str().to_str())
        .collect::<Option<Vec<_>>>()
        .map(|parts| parts.join("/"))
}

/// Load a partial configuration from a file at `path`, if it exists.
///
/// This loads either the file directly, or tries the same name with each
/// supported extension appended, then substituted.
///
/// A key no field accepts is ignored, and appended to `unknown` with the file
/// that wrote it, whether that is `path` or a file it extends.
/// The caller decides what becomes of those keys; see [`unknown::check`].
///
/// # Errors
///
/// See [`resolve_extends_graph`].
///
/// [`unknown::check`]: crate::unknown::check
pub fn load_partial_at_path<P: Into<PathBuf>>(
    path: P,
    unknown: &mut Vec<UnknownField>,
) -> Result<Option<PartialAppConfig>, Error> {
    load_partial_at_path_with_max_depth(path, MAX_EXTENDS_DEPTH, unknown)
}

/// Testable variant of [`load_partial_at_path`] that takes the `extends` depth
/// cap by parameter.
///
/// # Errors
///
/// See [`load_partial_at_path`].
fn load_partial_at_path_with_max_depth<P: Into<PathBuf>>(
    path: P,
    max_depth: u8,
    unknown: &mut Vec<UnknownField>,
) -> Result<Option<PartialAppConfig>, Error> {
    let mut stack = ExtendsStack::new(max_depth);
    let mut entries = Vec::new();

    match resolve_extends_graph(path, &mut stack, &mut entries) {
        Ok(()) => {}
        Err(Error::Schematic(schematic::ConfigError::MissingFile(_))) => return Ok(None),
        Err(error) => return Err(error),
    }

    // Each file is parsed from the contents the walk read, so the `extends` it
    // followed, the unknown keys reported, and the values loaded all come from
    // the same revision of the file, even when it is saved during the load.
    let mut loader = ConfigLoader::<AppConfig>::new();
    for entry in dedup_keep_last(entries) {
        unknown.extend(unknown_fields_in(&entry.path, &entry.content)?);
        loader.code(entry.content, entry.path)?;
    }

    loader.load_partial(&()).map(Some).map_err(Into::into)
}

/// The keys in `content`, the config file at `path`, that no field accepts.
///
/// Empty for a file in a format the loader does not read.
fn unknown_fields_in(path: &Path, content: &str) -> Result<Vec<UnknownField>, Error> {
    let Some(value) = parse_untyped(path, content)? else {
        return Ok(vec![]);
    };

    Ok(unknown_fields(&value, &Source::File(path.to_path_buf())))
}

/// Parse `content`, the config file at `path`, into an untyped value, in the
/// format its extension names.
///
/// The typed load ignores the keys a config type has no field for, so finding
/// them needs the file as it was written.
fn parse_untyped(path: &Path, content: &str) -> Result<Option<Value>, Error> {
    let source = FileSource::file(path, true)?;

    let (json, toml, yaml) = (
        JsonFormat::default(),
        TomlFormat::default(),
        YamlFormat::default(),
    );
    let formats: &[&dyn SourceFormat<Value>] = &[&json, &toml, &yaml];
    let Some(format) = formats.iter().find(|f| f.should_parse(&source)) else {
        return Ok(None);
    };

    Ok(Some(format.parse(&source, strip_bom(content), None)?))
}

/// Read the config file at `path`.
///
/// A file that went missing since it was found is a
/// [`ConfigError::MissingFile`], as one that was never there is.
fn read_config(path: &Path) -> Result<String, Error> {
    fs::read_to_string(path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            return ConfigError::MissingFile(path.to_path_buf()).into();
        }

        ConfigError::ReadFileFailed {
            path: path.to_path_buf(),
            error: Box::new(error),
        }
        .into()
    })
}

/// Read the `[loader]` section from the config file at `path`, without
/// resolving its `extends` tree.
///
/// Loader directives steer how the declaring entry itself is loaded, so only
/// the file's own section counts: a `[loader]` section in a file reached
/// through `extends` must not affect the entry ([RFD 038]).
///
/// # Errors
///
/// Can error if the file cannot be read or parsed.
///
/// [RFD 038]: https://jp.computer/rfd/038
pub fn load_loader_directives<P: AsRef<Path>>(path: P) -> Result<PartialLoaderConfig, Error> {
    Ok(ConfigLoader::<AppConfig>::new()
        .file(path.as_ref())?
        .load_partial(&())?
        .loader)
}

/// Load a partial configuration from a file at `path`, walking upwards until
/// either the filesystem root or `root` is reached.
///
/// At each directory level, it attempts to load a config file with the same
/// file name (e.g. `config.toml`).
/// All found configs are merged together, with deeper (more specific) paths
/// taking precedence over shallower ones.
///
/// Keys no field accepts are appended to `unknown`, as [`load_partial_at_path`]
/// does for a single file.
///
/// # Errors
///
/// Can error if file parsing fails, or if partial validation fails.
pub fn load_partial_at_path_recursive<P: Into<PathBuf>>(
    path: P,
    root: Option<&Utf8Path>,
    unknown: &mut Vec<UnknownField>,
) -> Result<Option<PartialAppConfig>, Error> {
    let path: PathBuf = path.into();

    // Extract the file name component (e.g. `config.toml`) that we'll look
    // for at every ancestor directory.
    let Some(file_name) = path.file_name().map(OsStr::to_os_string) else {
        return load_partial_at_path(&path, unknown).map(|p| p.filter(|_| path.is_file()));
    };

    // Collect candidate paths from deepest to shallowest.
    //
    // Uses `Path::parent()` to walk up the tree instead of manual iterator
    // manipulation, which avoids an infinite loop on Windows where
    // `Prefix("C:")` and `RootDir("\\"`) are separate components in
    // `Path::iter()` — stripping the root dir leaves the prefix, and
    // re-joining with the file name recreates the original absolute path.
    let mut candidates = vec![path.clone()];
    let mut dir = path.parent();

    while let Some(current) = dir {
        // Stop if we've reached the configured root.
        if root.is_some_and(|root| root == current) {
            break;
        }

        let Some(parent) = current.parent() else {
            break;
        };

        candidates.push(parent.join(&file_name));
        dir = Some(parent);
    }

    // Load and merge from shallowest to deepest, so that deeper (more specific)
    // paths take precedence.
    let mut result: Option<PartialAppConfig> = None;

    for candidate in candidates.into_iter().rev() {
        let partial = load_partial_at_path(&candidate, unknown)?;

        result = match (result, partial) {
            (Some(mut base), Some(specific)) => {
                base.merge(&(), specific)?;
                Some(base)
            }
            (base, specific) => base.or(specific),
        };
    }

    Ok(result)
}

/// Log the diagnostics for a freshly loaded configuration.
///
/// Emits the merged partial at debug level, dumps it to a temporary JSON file
/// at trace level, and reports tools that are missing their required `source`
/// field.
///
/// Call this once per invocation, where the layered configuration is assembled.
/// [`build`] itself is silent, because it also runs for every per-turn and
/// per-request configuration, which are not loads.
pub fn log_load_diagnostics(partial: &PartialAppConfig) {
    debug!("Loading configuration.");
    trace!(
        config = %trace_to_tmpfile("jp-config", partial),
        "Configuration details."
    );

    for (name, tool) in partial.conversation.tools.tools.iter() {
        if tool.source.is_none() {
            error!(
                tool = %name,
                "Tool config is missing required `source` field."
            );
        }
    }
}

/// Build a final configuration from merged partial configurations.
///
/// # Errors
///
/// Can error if partial validation fails.
pub fn build(partial: PartialAppConfig) -> Result<AppConfig, Error> {
    let mut config = AppConfig::from_partial_with_defaults(partial)?;

    // Resolve model aliases so downstream code can assume all model IDs are
    // concrete `ModelIdOrAliasConfig::Id` variants.
    config.resolve_aliases()?;

    // Sort instructions by position.
    config.assistant.instructions.sort_by_key(|a| a.position);

    // Sort sections by position.
    config
        .assistant
        .system_prompt_sections
        .sort_by_key(|a| a.position);

    Ok(config)
}

/// One config file in a resolved `extends` graph.
struct ExtendsEntry {
    /// Path to the file, with a valid extension resolved.
    path: PathBuf,

    /// Canonicalized path, used to recognize the same file reached through more
    /// than one `extends` branch.
    canonical: PathBuf,

    /// The file's contents, read once when the walk reached it.
    content: String,
}

/// Walk the `extends` graph rooted at `path`, collecting every file to load in
/// merge order (least specific first).
///
/// A file reached through several branches appears once per branch; use
/// [`dedup_keep_last`] to reduce the result to one entry per file.
///
/// If the file does not exist, the same name is retried with each supported
/// extension appended, then substituted.
///
/// # Errors
///
/// Returns [`Error::ExtendsCycle`] if a file extends itself through any chain,
/// [`Error::ExtendsDepthExceeded`] if nesting exceeds `stack`'s cap, and a
/// [`schematic::ConfigError::MissingFile`] if `path` does not resolve to a
/// file.
/// Parse failures in any visited file propagate.
fn resolve_extends_graph<P: Into<PathBuf>>(
    path: P,
    stack: &mut ExtendsStack,
    entries: &mut Vec<ExtendsEntry>,
) -> Result<(), Error> {
    let path: PathBuf = path.into();

    trace!(path = %path.display(), "Trying to open configuration file.");

    // The error carries the name as written, not the last candidate tried: the
    // latter is an extension the caller never asked for.
    let Some(path) = resolve_config_file(&path) else {
        return Err(Error::Schematic(schematic::ConfigError::MissingFile(path)));
    };

    info!(path = %path.display(), "Found configuration file.");

    // Canonicalize so that `./a.toml` and `a.toml` compare equal. If
    // canonicalization fails we fall back to the raw path; the depth cap in
    // `ExtendsStack` protects against cycles slipping through in that case.
    let canonical = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    stack.try_push(canonical.clone())?;
    let result = resolve_extends_of(&path, canonical, stack, entries);
    stack.pop();
    result
}

/// Resolve the `extends` declarations of the file at `path`, then record the
/// file itself between its `before` and `after` extensions.
///
/// The file is read once here, and the entry carries what was read.
fn resolve_extends_of(
    path: &Path,
    canonical: PathBuf,
    stack: &mut ExtendsStack,
    entries: &mut Vec<ExtendsEntry>,
) -> Result<(), Error> {
    let root = path.parent().map(Path::to_path_buf);
    let content = read_config(path)?;

    let (before, after): (Vec<_>, Vec<_>) = ConfigLoader::<AppConfig>::new()
        .code(content.as_str(), path)?
        .load_partial(&())?
        .extends
        .into_iter()
        .flatten()
        .partition(ExtendingRelativePath::is_before);

    resolve_extended_paths(before, root.as_deref(), stack, entries)?;

    entries.push(ExtendsEntry {
        path: path.to_path_buf(),
        canonical,
        content,
    });

    resolve_extended_paths(after, root.as_deref(), stack, entries)?;

    Ok(())
}

/// Resolve a list of `extends` declarations, expanding braces and globs.
///
/// Each brace alternative is resolved as if it were its own declaration.
fn resolve_extended_paths(
    extends: impl IntoIterator<Item = ExtendingRelativePath>,
    root: Option<&Path>,
    stack: &mut ExtendsStack,
    entries: &mut Vec<ExtendsEntry>,
) -> Result<(), Error> {
    let Some(root) = root else {
        return Ok(());
    };

    // Expand braces before joining `root`, so braces in the declaring file's
    // directory path stay literal.
    let alternatives = extends
        .into_iter()
        .flat_map(|path| expand_braces(path.as_str()));

    for path in alternatives {
        let path = RelativePath::new(&path).to_logical_path(root);
        let Some(path_str) = path.as_os_str().to_str() else {
            continue;
        };

        // Path without glob patterns, warn if it is not a file.
        if !is_glob_pattern(path_str) && !path.is_file() {
            warn!(path = %path.display(), "Unable to extend with non-existing file");
            continue;
        }

        for path in glob_files(path_str)? {
            // An extended file deleted between finding it and reading it is
            // skipped, as one that was never there is.
            match resolve_extends_graph(&path, stack, entries) {
                Err(Error::Schematic(ConfigError::MissingFile(_))) => {
                    warn!(path = %path.display(), "Unable to extend with non-existing file");
                }
                result => result?,
            }
        }
    }

    Ok(())
}

/// Reduce a resolved `extends` graph to one entry per file, keeping each file's
/// last position.
///
/// A file reached through two `extends` branches is loaded once.
/// Loading it twice re-applies `append` and `prepend` merge strategies,
/// duplicating prompt text, sections, instructions, and attachments.
///
/// The last position is kept rather than the first so that an `extends` array
/// keeps its declared precedence: in `extends = ["a.toml", "b.toml"]` where
/// `a.toml` also extends `b.toml`, `b.toml`'s values still override `a.toml`'s.
fn dedup_keep_last(entries: Vec<ExtendsEntry>) -> Vec<ExtendsEntry> {
    let mut last_index: HashMap<PathBuf, usize> = HashMap::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        last_index.insert(entry.canonical.clone(), index);
    }

    entries
        .into_iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            if last_index.get(&entry.canonical) == Some(&index) {
                return Some(entry);
            }

            debug!(
                path = %entry.path.display(),
                "Skipping repeat visit to extended configuration file."
            );
            None
        })
        .collect()
}

/// Define the name to serialize and deserialize for a unit variant.
#[macro_export]
macro_rules! named_unit_variant {
    ($variant:ident) => {
        $crate::named_unit_variant!(stringify!($variant), $variant);
    };
    ($variant:expr, $mod:ident) => {
        pub mod $mod {
            pub fn serialize<S>(serializer: S) -> Result<S::Ok, S::Error>
            where
                S: serde::Serializer,
            {
                serializer.serialize_str($variant)
            }

            pub fn deserialize<'de, D>(deserializer: D) -> Result<(), D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                struct V;
                impl<'de> serde::de::Visitor<'de> for V {
                    type Value = ();

                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str(concat!("\"", $variant, "\""))
                    }

                    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                        if value == $variant {
                            Ok(())
                        } else {
                            Err(E::invalid_value(serde::de::Unexpected::Str(value), &self))
                        }
                    }
                }

                deserializer.deserialize_str(V)
            }
        }
    };
}

/// Serialize a value to a temporary JSON file and return its path as a string.
///
/// Used by `trace!` fields to avoid dumping massive payloads into the log
/// stream.
/// The file is written to `std::env::temp_dir()` with the given `prefix`.
/// Returns `"<write failed>"` on I/O errors.
fn trace_to_tmpfile(prefix: &str, value: &impl serde::Serialize) -> String {
    let path = std::env::temp_dir().join(format!("{prefix}-{}.json", std::process::id()));
    match std::fs::write(
        &path,
        serde_json::to_string_pretty(value).unwrap_or_default(),
    ) {
        Ok(()) => path.display().to_string(),
        Err(_) => "<write failed>".to_owned(),
    }
}

#[cfg(test)]
#[path = "util_tests.rs"]
mod tests;
