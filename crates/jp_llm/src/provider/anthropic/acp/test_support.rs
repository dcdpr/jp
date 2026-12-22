//! Test-only support shared by the ACP route's tests: the recording login, the
//! query context, single-connection replay scripts, a capture of the
//! transport's usage diagnostic, and the runtimes the recorded provider suite
//! reaches Claude Code through.

use std::{
    collections::HashMap,
    env, fmt, mem,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

use camino::{Utf8Path, Utf8PathBuf};
use jp_credentials::{CATEGORY_LLM, CredentialSecret, CredentialStore, PROVIDER_ANTHROPIC};
use serde_json::Value;
use tracing::{
    Event, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{Layer, layer::Context};

use crate::{
    provider::{
        anthropic::acp::{
            Runtime,
            cassette::{
                Framed,
                tests::test_support::{self as replay, PreparedLog, Record, Replay},
            },
            inspect,
        },
        tests::test_support::AgentObserver,
    },
    query::QueryContext,
};

impl Runtime {
    /// Create a runtime that spawns the installed adapter and records every
    /// connection into `observed`'s cassette.
    pub(crate) fn recording(observed: &Observed) -> Self {
        Self(Arc::new(Record {
            path: observed.cassette.clone(),
            prepared: observed.prepared.clone(),
        }))
    }

    /// Create a runtime that replays connections in order from `observed`'s
    /// cassette without spawning a process.
    ///
    /// # Errors
    ///
    /// Returns an error when the cassette is missing or malformed.
    pub(crate) fn replaying(observed: &Observed) -> Result<Self, String> {
        Replay::open(&observed.cassette, observed.prepared.clone())
            .map(|replay| Self(Arc::new(replay)))
    }
}

/// Captures the prepared requests and observed tool results for a recorded
/// Claude Code route.
#[derive(Debug, Clone)]
pub(crate) struct Observed {
    cassette: PathBuf,
    prepared: PreparedLog,
}

impl Observed {
    /// Observe the connections recorded in, or replayed from, `cassette`.
    pub(crate) fn new(cassette: PathBuf) -> Self {
        Self {
            cassette,
            prepared: PreparedLog::default(),
        }
    }
}

impl AgentObserver for Observed {
    fn take_prepared(&self) -> Vec<Value> {
        mem::take(&mut *self.prepared.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn tool_results(&self) -> Result<HashMap<String, Result<String, String>>, String> {
        replay::read_at(&self.cassette).map(|frames| replay::tool_results(&frames))
    }
}

/// Return the Claude Code login directory to use when recording fixtures.
///
/// Picks the lexicographically first subscription profile registered via `jp
/// provider llm auth login anthropic`.
/// Returns `None` if no subscription profile is registered, falling back to
/// Claude Code's default login.
pub(crate) fn recording_login() -> Option<Utf8PathBuf> {
    let document = CredentialStore::file_default().ok()?.load().ok()?;
    document
        .profiles(CATEGORY_LLM, PROVIDER_ANTHROPIC)?
        .iter()
        .filter_map(|(name, credential)| match &credential.secret {
            CredentialSecret::External { directory } => Some((name, directory)),
            _ => None,
        })
        .min_by_key(|(name, _)| *name)
        .map(|(_, directory)| directory.clone())
}

/// Check that the installed runtime is the qualified pair and `login` is
/// active, before a recording spends subscription allowance.
///
/// A query on another runtime only warns, but a recording made with one is
/// rejected when it is replayed, so recording refuses it up front.
///
/// # Panics
///
/// Panics if the check fails or reports an unqualified runtime.
pub(crate) async fn inspect_qualified(login: Option<&Utf8Path>) {
    let notices = inspect(login)
        .await
        .expect("an installed adapter and an active login");
    assert!(
        notices.is_empty(),
        "recordings need the qualified runtime: {notices:?}"
    );
}

/// The query context the recorded tests run in: the current directory as the
/// root, with no MCP endpoint and no tool invocation.
pub(crate) fn context() -> QueryContext {
    QueryContext {
        root: Utf8PathBuf::from_path_buf(env::current_dir().unwrap()).unwrap(),
        mcp_endpoint: None,
        invocation: None,
    }
}

/// Read the cassette `name` and return the script of its one connection.
///
/// Panics if the cassette cannot be read or holds more than one connection.
pub(super) fn only_connection(name: &str) -> Vec<Framed> {
    let read = replay::read(name).unwrap_or_else(|error| panic!("{error}"));
    let mut scripts = replay::connections(read);
    assert_eq!(scripts.len(), 1, "`{name}` should hold one connection");
    scripts.remove(0)
}

/// Observer of the transport's usage diagnostic event, never of conversation
/// metadata.
#[derive(Clone, Default)]
pub(crate) struct UsageCapture(Arc<Mutex<Option<Value>>>);

impl UsageCapture {
    pub(crate) fn snapshot(&self) -> Option<Value> {
        self.0.lock().unwrap().clone()
    }
}

struct UsageVisitor(Option<Value>);
impl Visit for UsageVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "usage" {
            self.0 = Some(
                serde_json::from_str(&format!("{value:?}")).expect("usage diagnostic must be JSON"),
            );
        }
    }
}

impl<S: Subscriber> Layer<S> for UsageCapture {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        if event.metadata().target() != "jp_llm::provider::anthropic::acp::transport" {
            return;
        }
        let mut visitor = UsageVisitor(None);
        event.record(&mut visitor);
        if let Some(value) = visitor.0 {
            *self.0.lock().unwrap() = Some(value);
        }
    }
}
