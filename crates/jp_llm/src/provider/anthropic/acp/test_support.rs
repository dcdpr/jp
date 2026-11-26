//! Test-only support shared by the ACP route's tests: the recording login, the
//! query context, single-connection replay scripts, and a capture of the
//! transport's usage diagnostic.

use std::{
    env, fmt,
    sync::{Arc, Mutex},
};

use camino::Utf8PathBuf;
use jp_credentials::{CATEGORY_LLM, CredentialSecret, CredentialStore, PROVIDER_ANTHROPIC};
use serde_json::Value;
use tracing::{
    Event, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{Layer, layer::Context};

use crate::{
    provider::anthropic::acp::cassette::{Framed, tests::test_support as replay},
    query::QueryContext,
};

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
pub(crate) fn only_connection(name: &str) -> Vec<Framed> {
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
