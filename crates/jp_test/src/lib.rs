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

    /// What a recording writes in its place.
    pub placeholder: &'static str,
}

impl PrivateDirectory {
    /// The spellings of the path a fixture can hold, longest first.
    ///
    /// The path as the environment reports it, with `/` separators, and escaped
    /// once and twice as a JSON string holds it: a cassette line is JSON, a
    /// response body inside it is JSON text, and a model's answer inside that
    /// is escaped again.
    /// On a system whose paths have no backslashes these are all one string.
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

/// `text` as it appears between the quotes of a JSON string.
///
/// The escapes `serde_json` writes, so the result matches what a recording
/// holds.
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

/// The directories a recording must not name: the home directory, and the
/// per-user temporary directory where it is not the shared `/tmp`.
///
/// A recording reaches more of the machine than the request a test sends, such
/// as a server's model paths or an agent's working directory, and what it
/// repeats from there would reach the committed fixtures.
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

/// Replace every spelling of each directory in `text` with its placeholder.
///
/// See [`PrivateDirectory::forms`] for the spellings.
#[must_use]
pub fn redact_paths(text: &str, private: &[PrivateDirectory]) -> String {
    private.iter().fold(text.to_owned(), |text, directory| {
        directory
            .forms()
            .iter()
            .fold(text, |text, form| text.replace(form, directory.placeholder))
    })
}
