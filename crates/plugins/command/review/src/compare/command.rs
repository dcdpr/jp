//! A comparison read by running the commands of a configured comparison
//! (`plugins.command.review.options.comparisons`).
//!
//! [`Commands`] runs the `diff` command in the workspace root, without a shell,
//! and reads the diff it prints ([`super::diff`]).
//! The diff carries both sides of every changed text file, so the one command
//! answers which files changed, how, and what each held before.
//! The working-tree side is then read from disk, which is what a version
//! records: the diff's copy has to match it, and the command runs once more
//! when it doesn't, in case a file changed while the diff ran.
//! The `new_files` command adds the files the diff leaves out, such as those
//! git doesn't track yet.

use std::{
    collections::BTreeMap,
    fs, io,
    process::{Command, Output, Stdio},
};

use camino::{Utf8Component, Utf8Path};

use super::{
    Change, Compare, Side,
    diff::{self, Content, File, Unread},
};
use crate::{options::Comparison, store};

/// The commands of a configured comparison, with their arguments filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Commands {
    /// The comparison's name, for errors.
    name: String,
    diff: Vec<String>,
    new_files: Option<Vec<String>>,
}

/// Why a file of a diff couldn't be matched with the working tree.
enum Unmatched {
    /// The file at this path holds something other than the diff printed.
    Stale(String),

    /// A failure running the command again can't mend.
    Failed(String),
}

impl Commands {
    /// The commands of the comparison `name`, with each `{placeholder}` in
    /// their arguments replaced by its value: the one in `args`, or the
    /// comparison's default.
    ///
    /// Refused when `args` holds a value the comparison doesn't take
    /// ([`Comparison::arguments`]).
    pub(crate) fn new(
        name: &str,
        comparison: &Comparison,
        args: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let values = comparison
            .arguments(args)
            .map_err(|error| format!("The comparison `{name}` can't run: {error}"))?;
        let filled = |command: &Vec<String>| -> Vec<String> {
            command
                .iter()
                .map(|argument| {
                    values
                        .iter()
                        .fold(argument.clone(), |argument, (key, value)| {
                            argument.replace(&format!("{{{key}}}"), value)
                        })
                })
                .collect()
        };

        Ok(Self {
            name: name.to_owned(),
            diff: filled(&comparison.diff),
            new_files: comparison.new_files.as_ref().map(filled),
        })
    }

    /// Run the `diff` command in `root` and match each file it prints with the
    /// working tree.
    fn diffed(&self, root: &Utf8Path) -> Result<Vec<Change>, Unmatched> {
        let output = self
            .run(root, "diff", &self.diff)
            .map_err(Unmatched::Failed)?;
        // `diff` exits with 1 when it finds differences.
        if !output.status.success() && output.status.code() != Some(1) {
            return Err(Unmatched::Failed(self.failed("diff", &self.diff, &output)));
        }

        diff::parse(&output.stdout)
            .map_err(|unread| Unmatched::Failed(self.unread(unread)))?
            .into_iter()
            .map(|file| self.matched(root, file))
            .collect()
    }

    /// The change `file` describes, with its working-tree side as the file in
    /// `root` holds it.
    fn matched(&self, root: &Utf8Path, mut file: File) -> Result<Change, Unmatched> {
        let path = relative(&file.path).map_err(Unmatched::Failed)?;
        let renamed_from = file
            .renamed_from
            .as_deref()
            .map(relative)
            .transpose()
            .map_err(Unmatched::Failed)?;
        if file.special {
            return Ok(Change {
                path,
                renamed_from,
                before: printed(file.before),
                after: printed(file.after),
            });
        }

        let held = read(root, &path).map_err(Unmatched::Failed)?;
        let stale = || Unmatched::Stale(path.clone());
        let after = match (file.after, held) {
            (Content::Absent, None) => Side::Absent,
            // A diff that isn't git's prints an emptied file as an absent one.
            (Content::Absent, Some(held)) if held.is_empty() => Side::Text(String::new()),
            (Content::Absent, Some(_)) | (_, None) => return Err(stale()),
            (Content::Bytes(shown), Some(held)) => {
                if !same_lines(&shown, &held) {
                    return Err(self.differing(&path, &shown, &held));
                }
                if let Content::Bytes(before) = file.before {
                    file.before = Content::Bytes(with_endings_of(before, &shown, &held));
                }
                side(held)
            }
            (Content::Unchanged, Some(held)) => side(held),
            (Content::Binary(_), Some(held)) => Side::Binary(store::hash_bytes(&held)),
        };
        let before = match file.before {
            Content::Unchanged => after.clone(),
            other => printed(other),
        };

        Ok(Change {
            path,
            renamed_from,
            before,
            after,
        })
    }

    /// Why `held`, what the file at `path` holds, doesn't match `shown`, what
    /// the diff printed for it: the diff stopped before the file's end, or the
    /// file changed.
    fn differing(&self, path: &str, shown: &[u8], held: &[u8]) -> Unmatched {
        let printed = lines(shown).count();
        let cut_short = lines(held).count() > printed && lines(held).take(printed).eq(lines(shown));
        if cut_short {
            return Unmatched::Failed(self.unread(Unread::Partial(path.to_owned())));
        }

        Unmatched::Stale(path.to_owned())
    }

    /// The files the `new_files` command lists in `root` that `changes` doesn't
    /// hold, each as an added file.
    fn unlisted(&self, root: &Utf8Path, changes: &[Change]) -> Result<Vec<Change>, String> {
        let Some(command) = &self.new_files else {
            return Ok(vec![]);
        };
        let output = self.run(root, "new_files", command)?;
        if !output.status.success() {
            return Err(self.failed("new_files", command, &output));
        }

        let mut added = vec![];
        for line in output.stdout.split(|byte| *byte == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.is_empty() {
                continue;
            }
            let path = relative(&self.listed(line)?)?;
            if changes.iter().any(|change| change.path == path) {
                continue;
            }
            // A file gone since the command listed it is no file to add.
            if let Some(held) = read(root, &path)? {
                added.push(Change {
                    path,
                    renamed_from: None,
                    before: Side::Absent,
                    after: side(held),
                });
            }
        }

        Ok(added)
    }

    /// The path on one line of the `new_files` command's output, which git
    /// quotes when it holds special characters.
    fn listed(&self, line: &[u8]) -> Result<String, String> {
        let unread = || {
            format!(
                "The `new_files` command of the comparison `{}` printed a path that can't be \
                 read: `{}`.",
                self.name,
                String::from_utf8_lossy(line)
            )
        };
        if line.starts_with(b"\"") {
            return diff::unquoted(line)
                .map(|(path, _)| path)
                .map_err(|_| unread());
        }

        String::from_utf8(line.to_vec()).map_err(|_| unread())
    }

    /// Run `command`, the comparison's `option`, in `root`.
    fn run(&self, root: &Utf8Path, option: &str, command: &[String]) -> Result<Output, String> {
        let (program, arguments) = command
            .split_first()
            .ok_or_else(|| format!("The comparison `{}` has no `{option}` command.", self.name))?;

        Command::new(program)
            .args(arguments)
            .current_dir(root)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| {
                format!(
                    "The `{option}` command of the comparison `{}`, `{program}`, couldn't run: \
                     {error}",
                    self.name
                )
            })
    }

    /// What to say of `command`, the comparison's `option`, ending in `output`.
    fn failed(&self, option: &str, command: &[String], output: &Output) -> String {
        let said = String::from_utf8_lossy(&output.stderr);
        let said = match said.trim() {
            "" => String::new(),
            said => format!(": {said}"),
        };

        format!(
            "The `{option}` command of the comparison `{}`, `{}`, failed ({}){said}",
            self.name,
            command.join(" "),
            output.status
        )
    }

    /// What to say of a diff that couldn't be read.
    fn unread(&self, unread: Unread) -> String {
        match unread {
            Unread::Malformed(why) => format!(
                "The `diff` command of the comparison `{}` printed a diff that can't be read: \
                 {why}.",
                self.name
            ),
            Unread::Partial(path) => format!(
                "The `diff` command of the comparison `{}` printed only part of {path}. It has to \
                 print every line of a changed file as context: {}.",
                self.name,
                self.context_flag()
            ),
        }
    }

    /// How to make the program the `diff` command runs print every line of a
    /// file.
    fn context_flag(&self) -> &'static str {
        let program = self.diff.first().map_or_default(String::as_str);
        let program = Utf8Path::new(program).file_stem().unwrap_or(program);

        match program {
            "git" | "hg" => "pass it `--unified=1000000`",
            "jj" => "pass it `--context=1000000`",
            "diff" => "pass it `-U 1000000`",
            _ => "raise the number of context lines it prints",
        }
    }
}

impl Compare for Commands {
    fn changes(&self, root: &Utf8Path) -> Result<Vec<Change>, String> {
        let stale = |path: String| {
            format!(
                "The `diff` command of the comparison `{}` printed something other than {path} \
                 holds in the working tree, twice. A filter that rewrites the file when it is \
                 checked out causes that, as does a file that keeps changing.",
                self.name
            )
        };
        let mut changes = match self.diffed(root) {
            Ok(changes) => changes,
            Err(Unmatched::Failed(error)) => return Err(error),
            Err(Unmatched::Stale(_)) => match self.diffed(root) {
                Ok(changes) => changes,
                Err(Unmatched::Failed(error)) => return Err(error),
                Err(Unmatched::Stale(path)) => return Err(stale(path)),
            },
        };
        changes.extend(self.unlisted(root, &changes)?);
        changes.sort_by(|a, b| a.path.cmp(&b.path));
        changes.dedup_by(|later, earlier| later.path == earlier.path);

        Ok(changes)
    }
}

/// `path`, as a diff or a command names a file, as a path below the workspace
/// root separated by `/`.
///
/// Refused when it is absolute or climbs out with `..`, since the file is read
/// from the working tree next.
fn relative(path: &str) -> Result<String, String> {
    let mut parts = vec![];
    for component in Utf8Path::new(path).components() {
        match component {
            Utf8Component::CurDir => {}
            Utf8Component::Normal(part) => parts.push(part),
            _ => {
                return Err(format!(
                    "The comparison names a path outside the workspace: {path}"
                ));
            }
        }
    }
    if parts.is_empty() {
        return Err(format!(
            "The comparison names a path that is no file: `{path}`"
        ));
    }

    Ok(parts.join("/"))
}

/// What the file at `path` in `root` holds; `None` when there is none.
fn read(root: &Utf8Path, path: &str) -> Result<Option<Vec<u8>>, String> {
    match fs::read(root.join(path)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{path}: {error}")),
    }
}

/// `bytes` as one side of a change: text when they are UTF-8, and their hash
/// otherwise.
fn side(bytes: Vec<u8>) -> Side {
    match String::from_utf8(bytes) {
        Ok(text) => Side::Text(text),
        Err(error) => Side::Binary(store::hash_bytes(error.as_bytes())),
    }
}

/// One side of a change as the diff alone says it, for a side with no file in
/// the working tree to read.
fn printed(content: Content) -> Side {
    match content {
        Content::Absent => Side::Absent,
        Content::Bytes(bytes) => side(bytes),
        Content::Binary(id) => Side::Binary(id),
        Content::Unchanged => Side::Binary(String::new()),
    }
}

/// Each line of `bytes` without its `\n` or `\r\n`, and whether it ended in
/// one.
fn lines(bytes: &[u8]) -> impl Iterator<Item = (&[u8], bool)> {
    bytes.split_inclusive(|byte| *byte == b'\n').map(|line| {
        let content = line
            .strip_suffix(b"\r\n")
            .or_else(|| line.strip_suffix(b"\n"));

        (content.unwrap_or(line), content.is_some())
    })
}

/// Whether `shown` and `held` hold the same lines, whichever line endings each
/// uses: git can print `\n` for a file that holds `\r\n` on disk.
fn same_lines(shown: &[u8], held: &[u8]) -> bool {
    shown == held || lines(shown).eq(lines(held))
}

/// `before`, the base side of a file as the diff printed it, with the line
/// endings the file has on disk.
///
/// `shown` is the working-tree side as the diff printed it, and `held` what the
/// file holds: when they differ, they differ by line endings alone, and
/// `before` was printed with the same ones as `shown`.
/// Left as printed, every line of the file would read as changed.
fn with_endings_of(before: Vec<u8>, shown: &[u8], held: &[u8]) -> Vec<u8> {
    if shown == held {
        return before;
    }

    let ending: &[u8] = if held.windows(2).any(|pair| pair == b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    };
    let mut out = Vec::with_capacity(before.len());
    for (line, ended) in lines(&before) {
        out.extend_from_slice(line);
        if ended {
            out.extend_from_slice(ending);
        }
    }

    out
}

#[cfg(test)]
#[path = "command_tests.rs"]
mod tests;
