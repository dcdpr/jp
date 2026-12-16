//! The workspace's files as a git revision tracks them.
//!
//! Backs the `revision` argument of the read-only `fs_*` tools.
//! [`Revision::resolve`] resolves a revision string to a commit and lists the
//! regular files that commit tracks; file contents are read from the git object
//! database on demand.
//!
//! Paths are workspace-relative and `/`-separated: git runs from the workspace
//! root, and `git ls-tree` prints paths relative to the workspace root.

use std::collections::HashMap;

use camino::{Utf8Component, Utf8Path};
use ignore::gitignore::Gitignore;
use jp_process::ProcessRunner;
use jp_tool::lexical_workspace_relative;

use super::{
    source::{Contents, Haystack, IgnoreRules, Kind, Located, Source},
    utils::check_input_limits,
};
use crate::Error;

/// The files tracked by the commit a tool's `revision` argument names.
///
/// Symlinks and submodules are not among them: a path through one names
/// nothing, where the working tree would follow a symlink.
pub(crate) struct Revision<'a> {
    root: &'a Utf8Path,
    runner: &'a dyn ProcessRunner,
    env: &'a [(&'a str, &'a str)],

    /// Original revision string passed by the caller, used in error messages.
    name: String,

    /// Regular files the commit tracks under the workspace root.
    tracked: Vec<TrackedFile>,
}

/// A file tracked at a revision.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TrackedFile {
    /// Workspace-relative path using `/` separators.
    path: String,

    /// Git blob OID for the file's contents.
    oid: String,
}

impl<'a> Revision<'a> {
    /// Resolve `name` to a commit, peeling annotated tags, and list the files
    /// it tracks.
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

        let output = runner.run_with_env("git", &["ls-tree", "-r", "-z", &commit], root, env)?;
        if !output.success() {
            return Err(format!("git ls-tree failed: {}", output.stderr.trim()).into());
        }

        Ok(Ok(Self {
            root,
            runner,
            env,
            name: name.to_owned(),
            tracked: parse_ls_tree(&output.stdout),
        }))
    }

    /// The blob OID of each of `paths`, in order.
    fn oids<'p>(&self, paths: impl IntoIterator<Item = &'p str>) -> Result<Vec<&str>, Error> {
        let oids: HashMap<&str, &str> = self
            .tracked
            .iter()
            .map(|file| (file.path.as_str(), file.oid.as_str()))
            .collect();

        paths
            .into_iter()
            .map(|path| {
                oids.get(path).copied().ok_or_else(|| {
                    format!("`{path}` is not a file at revision `{}`", self.name).into()
                })
            })
            .collect()
    }

    /// Read the contents of each blob in `oids`, preserving order.
    ///
    /// Non-UTF-8 bytes are replaced with U+FFFD because process stdout is
    /// decoded lossily.
    fn read_blobs(&self, oids: &[&str]) -> Result<Vec<String>, Error> {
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

impl Source for Revision<'_> {
    fn root(&self) -> &Utf8Path {
        self.root
    }

    fn origin(&self) -> Option<String> {
        Some(format!("revision `{}`", self.name))
    }

    /// A commit has no symlinks to follow, so [`Located::path`] is the path as
    /// written, normalized.
    fn locate(&self, path: &str) -> Result<Located, String> {
        let path = git_path(path)?;
        let directory = format!("{path}/");

        let kind = if self.tracked.iter().any(|file| file.path == path) {
            Kind::File
        } else if self
            .tracked
            .iter()
            .any(|file| file.path.starts_with(&directory))
        {
            Kind::Directory
        } else {
            Kind::Missing
        };

        Ok(Located {
            lexical: path.clone().into(),
            path: path.into(),
            kind,
        })
    }

    /// The `.ignore` rules applied are the working tree's, not the commit's.
    fn files(
        &self,
        named: Option<&Located>,
        mut ignore: Option<&mut IgnoreRules>,
        _suppress: &Gitignore,
    ) -> Vec<String> {
        let directory = named.map(|named| format!("{}/", named.path));

        self.tracked
            .iter()
            .map(|file| file.path.as_str())
            .filter(|path| match named {
                None => true,
                Some(named) => match named.kind {
                    Kind::File => *path == named.path.as_str(),
                    Kind::Directory => directory
                        .as_deref()
                        .is_some_and(|directory| path.starts_with(directory)),
                    Kind::Other | Kind::Missing => path.starts_with(named.path.as_str()),
                },
            })
            .filter(|path| {
                ignore
                    .as_deref_mut()
                    .is_none_or(|rules| !rules.prunes(Utf8Path::new(path), false))
            })
            .map(ToOwned::to_owned)
            .collect()
    }

    /// Bytes that are not valid UTF-8 are replaced with U+FFFD.
    fn read(&self, file: &Located) -> Result<String, Error> {
        let oids = self.oids([file.path.as_str()])?;

        Ok(self.read_blobs(&oids)?.concat())
    }

    /// Reads every file in one `git cat-file --batch` call.
    fn haystacks(&self, files: Vec<String>) -> Result<Vec<Haystack>, Error> {
        let oids = self.oids(files.iter().map(String::as_str))?;
        let contents = self.read_blobs(&oids)?;

        Ok(files
            .into_iter()
            .zip(contents)
            .map(|(display, contents)| Haystack {
                display,
                contents: Contents::Text(contents),
            })
            .collect())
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
fn git_path(path: &str) -> Result<String, String> {
    check_input_limits(path)?;

    // `has_root` and the prefix check catch the shapes `is_absolute` misses on
    // Windows: `\foo` is rooted without a drive, and `C:foo` has a drive
    // without a root.
    let input = Utf8Path::new(path);
    let prefixed = input
        .components()
        .any(|component| matches!(component, Utf8Component::Prefix(_)));
    if input.is_absolute() || input.has_root() || prefixed {
        return Err("Path must be relative.".to_owned());
    }

    let cleaned =
        lexical_workspace_relative(input).ok_or("Path must not escape the workspace root.")?;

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
