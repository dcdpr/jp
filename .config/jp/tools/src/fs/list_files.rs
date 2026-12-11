use std::fmt::Write as _;

use camino::Utf8Path;
use ignore::gitignore::Gitignore;
use jp_tool::{AccessPolicy, Capability};

use super::{
    source::{IgnoreRules, Kind, Source},
    utils::{is_suppressed, suppressed_note},
};
use crate::{Error, to_list_with_root, util::OneOrMany};

/// Outcome of a listing: the files found, plus any requested path that
/// contributed nothing and why.
#[derive(Debug)]
pub(crate) struct Files {
    files: Vec<String>,
    skipped: Vec<Skipped>,
}

/// A requested path that produced no results, and the reason.
///
/// The two reasons carry different remedies, which is why they are not
/// collapsed: only the policy can open a denied path, and only the user can
/// hand over a suppressed one.
#[derive(Debug)]
enum Skipped {
    /// The access policy does not grant read on it.
    Denied(String),
    /// The tool may read it but never returns it.
    Suppressed(String),
}

impl Skipped {
    fn note(&self) -> String {
        match self {
            Self::Denied(path) => denied_note(path),
            Self::Suppressed(path) => suppressed_note(path),
        }
    }
}

impl Files {
    pub(crate) fn into_files(self) -> Vec<String> {
        self.files
    }

    /// One sentence per requested path that produced no results.
    ///
    /// Empty for a listing that covered everything it was asked about.
    pub(crate) fn notes(&self) -> Vec<String> {
        self.skipped.iter().map(Skipped::note).collect()
    }

    /// Render the listing as the tool's response.
    ///
    /// The files are one bulleted block inside `<results>`; a listing that
    /// matched nothing is a single sentence instead.
    /// Skip notes follow the block, outside it, so they cannot be read as part
    /// of the file set.
    pub(crate) fn render(&self) -> String {
        let mut out = if self.files.is_empty() {
            "No files found.".to_owned()
        } else {
            to_list_with_root(&self.files, "results")
        };

        for (index, note) in self.notes().iter().enumerate() {
            let separator = if index == 0 { "\n\n" } else { "\n" };
            let _ = write!(out, "{separator}Note: {note}");
        }

        out
    }
}

/// Report that a requested path was withheld by the access policy.
///
/// Reporting an empty result as though the path had been examined is what makes
/// a search read as evidence of absence.
/// The policy is not the reader's to change, so the way forward is the user:
/// naming that here is what lets the reader ask for the contents instead of
/// concluding they do not exist.
fn denied_note(path: &str) -> String {
    format!(
        "'{path}' is not readable by this tool and was skipped. If you need it, ask the user to \
         provide it."
    )
}

/// List the files of `source` that `prefixes` select and the tool may return.
///
/// Each prefix names a file, a directory, or failing both a partial path such
/// as `rfd/D`.
/// An empty prefix or a bare `.` names the whole workspace, which is also what
/// no prefixes at all list.
///
/// A prefix the access policy withholds, or one the `suppress` list covers, is
/// skipped, so the caller learns its request went unanswered.
///
/// `.ignore` rules prune what a prefix selects, unless the prefix names a file
/// or an ignored directory outright.
/// Ignore rules govern what a listing *surfaces*, not what the caller may name:
/// a path the caller already knows about is one it can already read, so hiding
/// it here would withhold nothing while breaking a legitimate request.
/// Paths that must stay closed however they are named are the access policy's
/// job, not the ignore rules'.
///
/// # Errors
///
/// Returns an error for a prefix that is absolute or outside the workspace.
pub(crate) fn fs_list_files(
    source: &dyn Source,
    access: Option<&AccessPolicy>,
    prefixes: Option<OneOrMany<String>>,
    extensions: Option<&OneOrMany<String>>,
    suppress: &Gitignore,
) -> std::result::Result<Files, Error> {
    let prefixes = prefixes.unwrap_or(OneOrMany::One(String::new())).into_vec();
    let mut ignore_rules = IgnoreRules::for_workspace(source.root());

    let mut files = vec![];
    let mut skipped = vec![];
    for prefix in &prefixes {
        let named = if prefix.is_empty() || prefix == "." {
            None
        } else {
            Some(source.locate(prefix)?)
        };

        let apply_ignore = match &named {
            None => true,
            Some(named) => {
                // Access is checked first because it is the harder boundary: a
                // path the tool may not read at all is not merely one it
                // declines to return.
                if access.is_some_and(|policy| !policy.permits(Capability::Read, &named.path)) {
                    skipped.push(Skipped::Denied(named.path.to_string()));
                    continue;
                }
                if is_suppressed(suppress, &named.forms()) {
                    skipped.push(Skipped::Suppressed(named.path.to_string()));
                    continue;
                }

                match named.kind {
                    Kind::File => false,
                    Kind::Directory => !ignore_rules.prunes(&named.path, true),
                    Kind::Other | Kind::Missing => true,
                }
            }
        };

        let selected = source.files(
            named.as_ref(),
            apply_ignore.then_some(&mut ignore_rules),
            suppress,
        );
        files.extend(
            selected
                .into_iter()
                .filter(|file| admits(Utf8Path::new(file), extensions, access, suppress)),
        );
    }

    files.sort();
    files.dedup();

    Ok(Files { files, skipped })
}

/// Whether a listing returns the file at `path`: it has an allowed extension,
/// is not suppressed, and is readable under the access policy.
///
/// A file without an extension passes any extension filter.
fn admits(
    path: &Utf8Path,
    extensions: Option<&OneOrMany<String>>,
    access: Option<&AccessPolicy>,
    suppress: &Gitignore,
) -> bool {
    let allowed_extension = extensions.is_none_or(|extensions| {
        path.extension()
            .is_none_or(|extension| extensions.iter().any(|allowed| allowed == extension))
    });

    allowed_extension
        && !is_suppressed(suppress, &[path])
        && access.is_none_or(|policy| policy.permits(Capability::Read, path))
}

#[cfg(test)]
#[path = "list_files_tests.rs"]
mod tests;
