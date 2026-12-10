//! The workspace's files as a git commit holds them.
//!
//! Backs the `revision` argument of `fs_read_file`, `fs_list_files`, and
//! `fs_grep_files`.
//! [`Revision::resolve`] turns the caller's revision into a commit,
//! [`Revision::tracked_files`] lists what that commit tracks, and
//! [`Revision::read_blobs`] reads file contents out of the object database.
//!
//! Paths are workspace-relative and `/`-separated: git is run from the
//! workspace root, and `git ls-tree` prints paths relative to it.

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

    /// The revision as the caller wrote it, for messages.
    name: String,

    /// The full commit id `name` resolved to.
    commit: String,
}

/// A file tracked at a revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrackedFile {
    /// Workspace-relative, `/`-separated.
    pub(crate) path: String,

    /// The blob id of the file's contents.
    pub(crate) oid: String,
}

impl<'a> Revision<'a> {
    /// Resolve `name` to the commit it names, peeling tags.
    ///
    /// The outer `Result` carries failures to run git; the inner one carries a
    /// message for a name that does not resolve to a commit.
    pub(crate) fn resolve(
        root: &'a Utf8Path,
        name: &str,
        runner: &'a dyn ProcessRunner,
        env: &'a [(&'a str, &'a str)],
    ) -> Result<Result<Self, String>, Error> {
        let not_a_commit = || Ok(Err(format!("Revision `{name}` does not name a commit.")));

        // The name is resolved as written before it is peeled: appending
        // `^{commit}` to it would change what some spellings mean, such as
        // `:/<text>`, whose search pattern runs to the end of the name.
        // `--end-of-options` keeps an option-shaped name (`--output=<file>`)
        // a positional, where it fails to resolve.
        let Some(object) = rev_parse(root, runner, env, name)? else {
            return not_a_commit();
        };

        // A hex id from the step above, so it cannot be read as an option.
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

    /// The workspace root git runs in, which listed paths are relative to.
    pub(crate) fn root(&self) -> &Utf8Path {
        self.root
    }

    /// The revision as the caller wrote it.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// Every regular file the commit tracks under the workspace root.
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

    /// The contents of each blob in `oids`, in the same order.
    ///
    /// Contents are decoded lossily, as all process output is.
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

/// The object id `spec` resolves to, or `None` if it does not resolve.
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

/// Normalize a tool-call path to the form `git ls-tree` prints.
///
/// # Errors
///
/// Returns a message for a path that is empty, absolute, escapes the workspace,
/// or exceeds the input limits.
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

/// Split `git cat-file --batch` output into the contents of each of `oids`.
///
/// Each object is printed as `<oid> <type> <size>\n<contents>\n`.
/// `size` counts bytes, and is exact for contents that decoded as UTF-8.
/// For contents that did not, lossy decoding changed their length, so the end
/// is found by looking for the next object's header instead.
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

        // What follows an object's contents: a newline, then the next header,
        // or nothing after the last object.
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
