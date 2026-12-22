//! Recording and replay of one ACP conversation.
//!
//! A cassette is the stdio counterpart of `jp_test::mock::Vcr`, which records
//! HTTP by proxying it.
//! ACP speaks newline-delimited JSON-RPC over a child process's pipes, so there
//! is nothing for an HTTP proxy to intercept; what carries across is the
//! convention.
//! `RECORD` is the same switch, fixtures live under the same `tests/fixtures`
//! root, and playing back without a recording reports the path that is missing.
//!
//! A recording taken against the installed adapter is the only non-circular
//! evidence that [`super::schema`] spells the protocol's field names correctly.
//! Those types are written by hand, so a fixture written from the same reading
//! of the specification would agree with them whether or not the adapter does.
//!
//! One query can open several connections, and a recording holds all of them,
//! the way an HTTP cassette holds every exchange a test made.
//! Each line is one framed message, numbered by the connection it belongs to:
//! `{"connection": 0, "from": "jp"|"agent", "message": {...}}`.

use std::{
    collections::HashMap,
    env, fs,
    io::Write as _,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tracing::{info, warn};

use super::rpc::{Side, Tap};

/// One framed message, tagged with the connection and the end that sent it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Framed {
    /// Which connection carried it, counting from zero within one process.
    #[serde(default)]
    pub(super) connection: usize,

    /// Which end sent it.
    pub(super) from: Side,

    /// The JSON-RPC message itself, exactly as it crossed the pipe.
    pub(super) message: Value,
}

/// Where one recorded conversation lives.
///
/// Prefers the package's `tests/fixtures` directory, which is where the rest of
/// the workspace keeps its cassettes.
/// `CARGO_MANIFEST_DIR` is unset when a release binary records a real query,
/// and the working directory is the only location that binary can be said to
/// have.
fn fixture(name: &str) -> PathBuf {
    let root = env::var_os("CARGO_MANIFEST_DIR").map_or_else(
        || PathBuf::from("."),
        |root| PathBuf::from(root).join("tests/fixtures"),
    );

    root.join("acp").join(format!("{name}.jsonl"))
}

/// Whether this run records rather than replays.
///
/// Reads `RECORD`, the switch the workspace's HTTP cassettes already use, so
/// one habit covers both.
pub(super) fn recording() -> bool {
    env::var("RECORD").is_ok()
}

/// The recording each named fixture is accumulating in this process.
///
/// A query opens one connection per request, and all of them belong in one
/// file; truncating per connection would leave only the last.
static RECORDINGS: LazyLock<Mutex<HashMap<PathBuf, Arc<Recording>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// One fixture being written, shared by every connection that lands in it.
struct Recording {
    file: Mutex<fs::File>,
    connections: AtomicUsize,
}

/// What a redacted value is replaced with.
const REDACTED: &str = "[redacted]";

/// Values a recording must not carry into the repository.
///
/// Each identifies the account that recorded it or the machine it ran on.
/// Replay excludes these fields when comparing requests, and JP supplies its
/// own working directory either way.
///
/// Named fields rather than a shape, so a field the adapter adds later is
/// recorded as-is.
/// A recording only changes when somebody deliberately re-records it, and that
/// diff is read before it merges.
/// A [`ANY_ELEMENT`] segment stands for every element of an array.
const SENSITIVE: &[&[&str]] = &[
    &["params", "authStatus", "account", "email"],
    &["params", "authStatus", "account", "organization"],
    // A login's organization is named after its email address by default.
    &["params", "accounts", ANY_ELEMENT, "email"],
    &["params", "accounts", ANY_ELEMENT, "organization"],
    &["params", "cwd"],
    &["params", "message", "cwd"],
    &["params", "message", "original_cwd"],
    &[
        "params",
        "_meta",
        "claudeCode",
        "options",
        "env",
        "CLAUDE_CONFIG_DIR",
    ],
    &[
        "params",
        "_meta",
        "claudeCode",
        "options",
        "env",
        "CLAUDE_SECURESTORAGE_CONFIG_DIR",
    ],
    &[
        "params",
        "_meta",
        "claudeCode",
        "options",
        "env",
        "CLAUDE_CODE_SHELL",
    ],
];

/// A path segment matching every element of an array.
const ANY_ELEMENT: &str = "*";

/// Call `visit` with each parent object of the leaf key in `path` that
/// `message` has, and the leaf key.
///
/// A parent exists when every intermediate key does; an [`ANY_ELEMENT`] segment
/// continues into each element of the array at that point.
fn for_each_parent(message: &mut Value, path: &[&str], visit: &mut impl FnMut(&mut Value, &str)) {
    let Some((leaf, parents)) = path.split_last() else {
        return;
    };
    descend(message, parents, leaf, visit);
}

fn descend(node: &mut Value, keys: &[&str], leaf: &str, visit: &mut impl FnMut(&mut Value, &str)) {
    let Some((key, rest)) = keys.split_first() else {
        visit(node, leaf);
        return;
    };

    if *key == ANY_ELEMENT {
        for element in node.as_array_mut().into_iter().flatten() {
            descend(element, rest, leaf, visit);
        }
    } else if let Some(child) = node.get_mut(*key) {
        descend(child, rest, leaf, visit);
    }
}

/// Replace each value at `path` that the message has.
fn redact(message: &mut Value, path: &[&str]) {
    for_each_parent(message, path, &mut |node, leaf| {
        if let Some(value) = node.get_mut(leaf) {
            *value = Value::String(REDACTED.to_owned());
        }
    });
}

impl Recording {
    fn write(&self, connection: usize, from: Side, message: &Value) {
        let mut message = message.clone();
        for path in SENSITIVE {
            redact(&mut message, path);
        }

        let line = serde_json::to_string(&Framed {
            connection,
            from,
            message,
        })
        .expect("a framed message is JSON");
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = writeln!(file, "{line}") {
            warn!(%error, "Could not append to the ACP recording");
        }
    }
}

/// Observe a connection into `<name>.jsonl`, or observe nothing.
///
/// Returns an inert tap unless `RECORD` is set, so the production call site
/// carries no branch of its own.
/// An unwritable path disables recording rather than failing the query: a
/// qualification run that reaches the adapter and loses its transcript is still
/// a qualification run.
pub(super) fn tap(name: &str) -> Tap {
    if !recording() {
        return Tap::none();
    }

    recorder(&fixture(name))
}

/// Observe one connection into `path`, numbering it after its predecessors.
///
/// The file is truncated when this process first records into it, and appended
/// to by every connection after that.
fn recorder(path: &Path) -> Tap {
    let mut recordings = RECORDINGS.lock().unwrap_or_else(PoisonError::into_inner);
    let recording = match recordings.get(path) {
        Some(recording) => recording.clone(),
        None => match create(path) {
            Ok(file) => {
                info!(path = %path.display(), "Recording the ACP conversation");
                let recording = Arc::new(Recording {
                    file: Mutex::new(file),
                    connections: AtomicUsize::new(0),
                });
                recordings.insert(path.to_owned(), recording.clone());
                recording
            }
            Err(error) => {
                warn!(%error, path = %path.display(), "Could not open the ACP recording");
                return Tap::none();
            }
        },
    };
    drop(recordings);

    let connection = recording.connections.fetch_add(1, Ordering::Relaxed);
    Tap::new(move |from, message| recording.write(connection, from, message))
}

/// Truncate `path` and open it for writing, creating its directory.
fn create(path: &Path) -> std::io::Result<fs::File> {
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }

    fs::File::create(path)
}

#[cfg(test)]
pub(super) mod tests;
