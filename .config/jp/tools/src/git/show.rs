use std::{
    collections::HashSet,
    fmt::{self, Write},
    ops::Add,
};

use camino::Utf8Path;
use jp_process::{ProcessRunner, SystemProcessRunner};
use serde_json::{Map, Value};

use super::{
    attributes::generated_paths,
    env_from_options,
    fold::{
        ChangedFile, Folded, attribute_paths, common_dir, fold_generated,
        keep_renames_from_visible, unfold_requested,
    },
};
use crate::{
    Result, to_list_with_root,
    util::{OneOrMany, ToolResult, error},
};

/// NUL-separated format for the metadata header.
/// Fields: full hash, short hash, author name, author date (ISO), body.
/// The body (%B) must be last since it can contain newlines.
const SHOW_FORMAT: &str = "%H%x00%h%x00%an%x00%aI%x00%B";

/// Sentinel separating the formatted header from `--numstat` output.
/// Must not contain NUL bytes (can't pass those in process args) and must be
/// unlikely to appear in commit messages.
const STAT_SEPARATOR: &str = "<<--JP-NUMSTAT-->>";

#[derive(Debug, PartialEq)]
struct ShowOutput {
    hash: String,
    short_hash: String,
    author: String,
    date: String,
    message: String,
    files: Vec<FileStat>,
}

#[derive(Debug, PartialEq)]
struct FileStat {
    path: String,

    /// Source path for a renamed or copied file.
    source: Option<String>,

    /// `None` for a binary file.
    lines: Option<LineCounts>,
}

/// Insertion and deletion line counts for a text file.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct LineCounts {
    insertions: u64,
    deletions: u64,
}

impl Add for LineCounts {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            insertions: self.insertions + other.insertions,
            deletions: self.deletions + other.deletions,
        }
    }
}

impl fmt::Display for LineCounts {
    /// Format as `+3,-1`, `+3`, `-1`, or empty when both counts are zero.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.insertions, self.deletions) {
            (0, 0) => Ok(()),
            (insertions, 0) => write!(f, "+{insertions}"),
            (0, deletions) => write!(f, "-{deletions}"),
            (insertions, deletions) => write!(f, "+{insertions},-{deletions}"),
        }
    }
}

impl ChangedFile for FileStat {
    fn path(&self) -> &str {
        &self.path
    }

    fn source(&self) -> Option<&str> {
        self.source.as_deref()
    }
}

/// One line of the `<files>` listing.
impl fmt::Display for Folded<'_, FileStat> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut notes = Vec::new();
        let lines = match self {
            Self::File(file) => {
                write_path(f, file)?;
                file.lines
            }
            Self::Generated(files) => {
                notes.push("generated".to_owned());
                if let [file] = files.as_slice() {
                    write_path(f, file)?;
                    file.lines
                } else {
                    write!(f, "{}/", common_dir(files))?;
                    notes.push(format!("{} files", files.len()));

                    // Binary files count toward the file total but have no line
                    // counts.
                    Some(
                        files
                            .iter()
                            .filter_map(|file| file.lines)
                            .fold(LineCounts::default(), Add::add),
                    )
                }
            }
        };

        match lines {
            None => notes.push("binary".to_owned()),
            Some(lines) if lines != LineCounts::default() => notes.push(lines.to_string()),
            Some(_) => {}
        }

        if notes.is_empty() {
            return Ok(());
        }
        write!(f, " ({})", notes.join(", "))
    }
}

fn write_path(f: &mut fmt::Formatter<'_>, file: &FileStat) -> fmt::Result {
    match &file.source {
        Some(source) => write!(f, "{source} => {}", file.path),
        None => f.write_str(&file.path),
    }
}

pub(crate) async fn git_show(
    root: &Utf8Path,
    revision: String,
    paths: Option<OneOrMany<String>>,
    options: &Map<String, Value>,
) -> ToolResult {
    let paths = paths.unwrap_or_default();
    let env = env_from_options(options);
    git_show_impl(root, &revision, &paths, &SystemProcessRunner, &env)
}

fn git_show_impl<R: ProcessRunner>(
    root: &Utf8Path,
    revision: &str,
    paths: &[String],
    runner: &R,
    env: &[(&str, &str)],
) -> ToolResult {
    let object = match resolve_object(root, revision, runner, env)? {
        Ok(object) => object,
        Err(message) => return error(message),
    };

    // Append a sentinel after the format so we can reliably split the formatted
    // header from the --numstat output that follows.
    let format_arg = format!("--format={SHOW_FORMAT}{STAT_SEPARATOR}");

    // `^{commit}` peels an annotated tag to its commit; on a commit it is a
    // no-op. `object` is a hex OID from `resolve_object`, so it cannot be
    // parsed as an option.
    let commit = format!("{object}^{{commit}}");
    let mut args = vec!["show", format_arg.as_str(), "--numstat", "-z"];
    if !paths.is_empty() {
        // With a pathspec, `git show` omits commits that have no matching
        // changes. `--sparse` keeps the commit header even when no files match.
        args.push("--sparse");
    }
    args.extend(["--end-of-options", commit.as_str(), "--"]);
    args.extend(paths.iter().map(String::as_str));

    let output = runner.run_with_env("git", &args, root, env)?;

    if !output.status.is_success() {
        return error(format!("git show failed: {}", output.stderr.trim()));
    }

    let show = parse_show_output(&output.stdout)?;

    let changed: Vec<&str> = show.files.iter().map(|file| file.path.as_str()).collect();
    let mut generated = match generated_paths(root, &attribute_paths(&show.files), runner, env)? {
        Ok(generated) => generated,
        Err(message) => return error(message),
    };
    keep_renames_from_visible(&show.files, &mut generated);
    unfold_requested(paths, &changed, &mut generated);

    Ok(format_show_output(&show, &generated, !paths.is_empty())?.into())
}

/// Resolve `revision` to the OID of the commit or tag object it names.
///
/// Returns `Err` when invoking git fails, and `Ok(Err(message))` when
/// `revision` names a non-commit/tag object (such as a `<rev>:<path>` blob or a
/// tree) or cannot be resolved.
///
/// Passes `revision` on stdin to `git cat-file --batch-check` rather than as a
/// CLI argument, so option-shaped values cannot be parsed as flags.
fn resolve_object<R: ProcessRunner>(
    root: &Utf8Path,
    revision: &str,
    runner: &R,
    env: &[(&str, &str)],
) -> Result<std::result::Result<String, String>> {
    // `--batch-check` reads one object name per line, so a second line would
    // be a second query whose answer is never read.
    if revision.contains(['\n', '\r']) {
        return Ok(Err("`revision` must be a single line.".to_owned()));
    }

    let output = runner.run_with_env_and_stdin(
        "git",
        &["cat-file", "--batch-check=%(objectname) %(objecttype)"],
        root,
        env,
        Some(&format!("{revision}\n")),
    )?;

    if !output.status.is_success() {
        return Ok(Err(format!(
            "git cat-file failed: {}",
            output.stderr.trim()
        )));
    }

    // A found object prints `<id> <type>`; an unknown name prints `<name>
    // missing` or `<name> ambiguous`, where the name itself may contain spaces.
    let line = output.stdout.lines().next().unwrap_or_default();
    let Some((object, kind)) = line.rsplit_once(' ') else {
        return Err(format!("unexpected git cat-file output: `{line}`").into());
    };

    Ok(match kind {
        "commit" | "tag" => Ok(object.to_owned()),
        "missing" => Err(format!("Revision `{revision}` not found.")),
        "ambiguous" => Err(format!(
            "Revision `{revision}` is ambiguous. Use a longer hash."
        )),
        kind => Err(format!(
            "Revision `{revision}` names a {kind}, not a commit. `git_show` shows commits only. \
             To read a file as it was at a revision, use `fs_read_file` with its `revision` \
             argument."
        )),
    })
}

/// Render `show` as XML, folding paths in `generated`.
///
/// When `filtered` is `true` and `show.files` is empty, renders a message
/// noting that no files changed under the requested paths instead of omitting
/// `<files>`.
fn format_show_output(
    show: &ShowOutput,
    generated: &HashSet<String>,
    filtered: bool,
) -> Result<String> {
    let mut out = String::from("<git_show>\n");
    writeln!(out, "  <hash>{}</hash>", show.hash)?;
    writeln!(out, "  <short_hash>{}</short_hash>", show.short_hash)?;
    writeln!(out, "  <author>{}</author>", show.author)?;
    writeln!(out, "  <date>{}</date>", show.date)?;

    out.push_str("  <message>\n");
    for line in show.message.lines() {
        writeln!(out, "    {line}")?;
    }
    out.push_str("  </message>\n");

    // Nested one level inside `<git_show>`, so every line of the block carries
    // the surrounding indentation.
    if !show.files.is_empty() {
        let listed = fold_generated(&show.files, generated);
        for line in to_list_with_root(&listed, "files").lines() {
            writeln!(out, "  {line}")?;
        }
    } else if filtered {
        out.push_str("  <files>No changed files under the given paths.</files>\n");
    }

    out.push_str("</git_show>");

    Ok(out)
}

fn parse_show_output(stdout: &str) -> Result<ShowOutput> {
    let (header, stat_section) = stdout
        .split_once(STAT_SEPARATOR)
        .ok_or("unexpected git show output: missing stat separator")?;

    let parts: Vec<&str> = header.splitn(5, '\0').collect();
    if parts.len() < 5 {
        return Err(format!(
            "unexpected git show header format: expected 5 fields, got {}",
            parts.len()
        )
        .into());
    }

    let message = parts[4].trim().to_string();
    let files = parse_numstat(stat_section);

    Ok(ShowOutput {
        hash: parts[0].to_string(),
        short_hash: parts[1].to_string(),
        author: parts[2].to_string(),
        date: parts[3].to_string(),
        message,
        files,
    })
}

/// Parse `--numstat -z` output into structured file stats.
///
/// Each file is `insertions\tdeletions\tpath\0`, with `-` for both counts of a
/// binary file.
/// A rename or copy leaves the path empty and follows it with `source\0path\0`.
/// Paths are written verbatim, without git's quoting.
fn parse_numstat(stat_section: &str) -> Vec<FileStat> {
    // Git writes a leading `\n` or `\0` between the format header and
    // `--numstat -z` output.
    let mut fields = stat_section.trim_start_matches(['\n', '\0']).split('\0');
    let mut files = Vec::new();

    while let Some(field) = fields.next() {
        let mut parts = field.splitn(3, '\t');
        let (Some(insertions), Some(deletions), Some(path)) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };

        let lines = match (insertions.parse(), deletions.parse()) {
            (Ok(insertions), Ok(deletions)) => Some(LineCounts {
                insertions,
                deletions,
            }),
            _ => None,
        };

        let (source, path) = if path.is_empty() {
            let (Some(source), Some(path)) = (fields.next(), fields.next()) else {
                continue;
            };
            (Some(source.to_owned()), path)
        } else {
            (None, path)
        };

        files.push(FileStat {
            path: path.to_owned(),
            source,
            lines,
        });
    }

    files
}

#[cfg(test)]
#[path = "show_tests.rs"]
mod tests;
