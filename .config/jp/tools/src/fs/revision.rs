//! Reading workspace files tracked at a git revision.
//!
//! Backs the `revision` argument of the read-only `fs_*` tools.
//! [`Revision::resolve`] resolves a revision string to a commit,
//! [`Revision::tracked_files`] lists the regular files tracked at that commit,
//! and [`Revision::read_blobs`] reads blob contents from the git object
//! database.
//!
//! Paths are workspace-relative and `/`-separated: git runs from the workspace
//! root, and `git ls-tree` prints paths relative to the workspace root.

use camino::Utf8Path;
use jp_process::ProcessRunner;
use jp_tool::lexical_workspace_relative;

use super::utils::check_input_limits;
use crate::Error;

/// A commit resolved from a tool's `revision` argument.
pub(crate) struct Revision<'a> {
    root: &'a Utf8Path,
    runner: &'a dyn ProcessRunner,
    env: &'a [(&'a str, &'a str)],

    /// Original revision string passed by the caller, used in error messages.
    name: String,

    /// Full commit OID resolved from `name`.
    commit: String,
}

/// A file tracked at a revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrackedFile {
    /// Workspace-relative path using `/` separators.
    pub(crate) path: String,

    /// Git blob OID for the file's contents.
    pub(crate) oid: String,
}

impl<'a> Revision<'a> {
    /// Resolve `name` to a commit, peeling annotated tags.
    ///
    /// Returns `Err` when invoking git fails, and `Ok(Err(message))` when
    /// `name` does not resolve to a commit.
    pub(crate) fn resolve(
        root: &'a Utf8Path,
        name: &str,
        runner: &'a dyn ProcessRunner,
        env: &'a [(&'a str, &'a str)],
    ) -> Result<Result<Self, String>, Error> {
        let not_a_commit = || Ok(Err(format!("Revision `{name}` does not name a commit.")));

        // Resolve `name` before peeling: appending `^{commit}` directly would
        // alter specs like `:/<text>`, where the search pattern runs to the end
        // of the string. `--end-of-options` ensures option-shaped values (such
        // as `--output=<file>`) are treated as positional arguments.
        let Some(object) = rev_parse(root, runner, env, name)? else {
            return not_a_commit();
        };

        // `object` is a hex OID from `rev_parse`, so it cannot be parsed as an
        // option.
        let Some(commit) = rev_parse(root, runner, env, &format!("{object}^{{commit}}"))? else {
            return not_a_commit();
        };

        Ok(Ok(Self {
            root,
            runner,
            env,
            name: name.to_owned(),
            commit,
        }))
    }

    /// Workspace root passed to git; all listed paths are relative to this
    /// root.
    pub(crate) fn root(&self) -> &Utf8Path {
        self.root
    }

    /// Original revision string passed by the caller.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// List all regular files tracked by this commit under the workspace root.
    ///
    /// Symlinks and submodules are omitted, matching the working-tree listing,
    /// which does not follow links.
    pub(crate) fn tracked_files(&self) -> Result<Vec<TrackedFile>, Error> {
        let output = self.runner.run_with_env(
            "git",
            &["ls-tree", "-r", "-z", &self.commit],
            self.root,
            self.env,
        )?;

        if !output.success() {
            return Err(format!("git ls-tree failed: {}", output.stderr.trim()).into());
        }

        Ok(parse_ls_tree(&output.stdout))
    }

    /// Read the contents of each blob in `oids`, preserving order.
    ///
    /// Non-UTF-8 bytes are replaced with U+FFFD because process stdout is
    /// decoded lossily.
    pub(crate) fn read_blobs(&self, oids: &[&str]) -> Result<Vec<String>, Error> {
        if oids.is_empty() {
            return Ok(vec![]);
        }

        let mut stdin = oids.join("\n");
        stdin.push('\n');

        let output = self.runner.run_with_env_and_stdin(
            "git",
            &["cat-file", "--batch"],
            self.root,
            self.env,
            Some(&stdin),
        )?;

        if !output.success() {
            return Err(format!("git cat-file failed: {}", output.stderr.trim()).into());
        }

        parse_batch(&output.stdout, oids)
    }
}

/// Resolve `spec` to a git object ID, returning `None` if it does not exist.
fn rev_parse(
    root: &Utf8Path,
    runner: &dyn ProcessRunner,
    env: &[(&str, &str)],
    spec: &str,
) -> Result<Option<String>, Error> {
    let output = runner.run_with_env(
        "git",
        &["rev-parse", "--verify", "--quiet", "--end-of-options", spec],
        root,
        env,
    )?;

    let id = output.stdout.trim();
    Ok((output.success() && !id.is_empty()).then(|| id.to_owned()))
}

/// Normalize a workspace path to the `/`-separated form emitted by `git
/// ls-tree`.
///
/// # Errors
///
/// Returns an error message if `path` is empty, absolute, escapes the workspace
/// root, or exceeds input limits.
pub(crate) fn git_path(path: &str) -> Result<String, String> {
    check_input_limits(path)?;

    let cleaned = lexical_workspace_relative(Utf8Path::new(path))
        .ok_or("Path must be relative and must not escape the workspace root.")?;

    Ok(cleaned
        .components()
        .map(|component| component.as_str())
        .collect::<Vec<_>>()
        .join("/"))
}

/// Parse `git ls-tree -r -z` output.
///
/// Each entry is `<mode> SP <type> SP <oid> TAB <path>`, terminated by NUL.
/// Only regular blobs are kept: mode `120000` is a symlink, and type `commit`
/// is a submodule.
fn parse_ls_tree(stdout: &str) -> Vec<TrackedFile> {
    stdout
        .split('\0')
        .filter_map(|entry| {
            let (meta, path) = entry.split_once('\t')?;
            let mut meta = meta.split(' ');
            let mode = meta.next()?;
            let kind = meta.next()?;
            let oid = meta.next()?;

            if kind != "blob" || mode == "120000" {
                return None;
            }

            Some(TrackedFile {
                path: path.to_owned(),
                oid: oid.to_owned(),
            })
        })
        .collect()
}

/// Parse `git cat-file --batch` output into one string per blob in `oids`.
///
/// Each object has the format `<oid> <type> <size>\n<contents>\n`.
/// `size` is the raw byte count, which matches the decoded string's byte size
/// for valid UTF-8.
/// When lossy decoding replaces invalid bytes and changes the byte size, the
/// parser falls back to scanning for the next object's header.
fn parse_batch(stdout: &str, oids: &[&str]) -> Result<Vec<String>, Error> {
    let mut rest = stdout;
    let mut contents = Vec::with_capacity(oids.len());

    for (index, oid) in oids.iter().enumerate() {
        let (header, after) = rest
            .split_once('\n')
            .ok_or_else(|| format!("git cat-file output ended before object {oid}"))?;

        let mut fields = header.split(' ');
        let (Some(id), Some("blob"), Some(size)) = (fields.next(), fields.next(), fields.next())
        else {
            return Err(format!("unexpected git cat-file header: `{header}`").into());
        };
        if id != *oid {
            return Err(format!("git cat-file returned {id} where {oid} was expected").into());
        }
        let size: usize = size
            .parse()
            .map_err(|_| format!("unexpected git cat-file header: `{header}`"))?;

        // Each object's contents end with `\n` followed by the next object's
        // header, or EOF after the last object.
        let next = oids.get(index + 1).map(|next| format!("{next} "));
        let ends_at = |end: usize| {
            after.get(end..).is_some_and(|tail| {
                tail.strip_prefix('\n').is_some_and(|tail| match &next {
                    Some(next) => tail.starts_with(next.as_str()),
                    None => tail.is_empty(),
                })
            })
        };

        let end = if ends_at(size) {
            size
        } else {
            match &next {
                Some(next) => after
                    .find(&format!("\n{next}"))
                    .ok_or_else(|| format!("git cat-file output ended inside object {oid}"))?,
                None => after.strip_suffix('\n').unwrap_or(after).len(),
            }
        };

        contents.push(after[..end].to_owned());
        rest = after.get(end + 1..).unwrap_or_default();
    }

    Ok(contents)
}

#[cfg(test)]
#[path = "revision_tests.rs"]
mod tests;
