use std::{env, path::PathBuf};

pub mod env_var;
pub mod macros;
pub mod mock;

pub type Result = std::result::Result<(), Box<dyn std::error::Error>>;
pub use test_log::test;

/// Absolute path to the calling package's `tests/fixtures` directory.
///
/// Read from the `CARGO_MANIFEST_DIR` environment variable, which both `cargo
/// test` and `cargo nextest` set for the process running a test, keyed to the
/// package that test belongs to.
///
/// Reading it at runtime rather than through the compile-time macro keeps the
/// path correct when a test binary is shared between git worktrees through a
/// common target directory: the macro records whichever worktree built the
/// binary, which is not necessarily the one running it.
///
/// # Panics
///
/// Panics if the variable is unset, which happens when a test binary is
/// launched directly instead of through cargo or nextest.
/// Failing here beats returning a path that quietly resolves outside the
/// package.
#[must_use]
pub fn fixtures_dir() -> PathBuf {
    let root = env::var_os("CARGO_MANIFEST_DIR")
        .expect("CARGO_MANIFEST_DIR: run tests via `cargo test` or `cargo nextest`");

    PathBuf::from(root).join("tests/fixtures")
}

/// A directory private to the user running the tests, which recordings must not
/// name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateDirectory {
    /// The absolute path, without a trailing separator.
    pub path: String,

    /// Replacement placeholder written into recordings.
    pub placeholder: &'static str,
}

impl PrivateDirectory {
    /// Return every encoded form of this path that can appear in a fixture,
    /// ordered longest first.
    ///
    /// Includes the raw path, a forward-slash variant, and single- and
    /// double-JSON-escaped forms (a cassette line is JSON, a response body
    /// inside it is JSON text, and a model's answer inside that is escaped
    /// again).
    /// On systems whose paths contain no backslashes, these collapse to a
    /// single entry.
    #[must_use]
    pub fn forms(&self) -> Vec<String> {
        let once = json_escape(&self.path);
        let twice = json_escape(&once);
        let slashed = self.path.replace('\\', "/");

        let mut forms = vec![twice, once, self.path.clone(), slashed];
        forms.sort_by_key(|form| std::cmp::Reverse(form.len()));
        forms.dedup();
        forms
    }
}

/// Escape `text` as a JSON string body (without surrounding quotes), matching
/// `serde_json`'s escaping rules.
fn json_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            '\u{08}' => escaped.push_str("\\b"),
            '\u{0c}' => escaped.push_str("\\f"),
            c if c < ' ' => escaped.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => escaped.push(c),
        }
    }
    escaped
}

/// Return the user-specific directories that recordings must not contain: the
/// home directory and, when distinct from `/tmp`, the per-user temporary
/// directory.
///
/// Recorded responses can leak local paths such as a server's model paths or an
/// agent's working directory into committed fixtures.
#[must_use]
pub fn private_directories() -> Vec<PrivateDirectory> {
    let home = env::var("HOME")
        .or_else(|_| env::var("USERPROFILE"))
        .ok()
        .map(|path| PrivateDirectory {
            path: path.trim_end_matches(['/', '\\']).to_owned(),
            placeholder: "~",
        });

    let temp = env::temp_dir()
        .to_string_lossy()
        .trim_end_matches(['/', '\\'])
        .to_owned();
    let temp = (!temp.is_empty() && temp != "/tmp").then_some(PrivateDirectory {
        path: temp,
        placeholder: "[temp]",
    });

    home.into_iter()
        .chain(temp)
        .filter(|directory| !directory.path.is_empty())
        .collect()
}

/// Replace every encoded form of each directory in `text` with its placeholder.
///
/// See [`PrivateDirectory::forms`] for the matched forms.
#[must_use]
pub fn redact_paths(text: &str, private: &[PrivateDirectory]) -> String {
    private.iter().fold(text.to_owned(), |text, directory| {
        directory
            .forms()
            .iter()
            .fold(text, |text, form| text.replace(form, directory.placeholder))
    })
}
