use std::{
    fs,
    sync::{Arc, Mutex},
};

use camino::Utf8PathBuf;
use camino_tempfile::NamedUtf8TempFile;
use tracing::{Event as TracingEvent, Level, Subscriber, event, subscriber::with_default};
use tracing_subscriber::{EnvFilter, Layer, layer::Context as LayerContext, registry};

use super::*;

/// Records the level of every event that reaches it.
#[derive(Clone, Default)]
struct Levels(Arc<Mutex<Vec<Level>>>);

impl<S: Subscriber> Layer<S> for Levels {
    fn on_event(&self, event: &TracingEvent<'_>, _: LayerContext<'_, S>) {
        self.0.lock().unwrap().push(*event.metadata().level());
    }
}

// The ACP protocol module traces full Claude Code SDK messages, which the
// trace log omits; debug events (such as rate-limit reports) are kept.
#[test]
fn the_trace_log_keeps_acp_protocol_debug_events_but_not_its_message_dump() {
    let levels = Levels::default();
    let subscriber = registry().with(
        levels
            .clone()
            .with_filter(EnvFilter::new(file_log_filter())),
    );

    with_default(subscriber, || {
        event!(
            target: "jp_llm::provider::anthropic::acp::protocol",
            Level::DEBUG,
            "a decision"
        );
        event!(
            target: "jp_llm::provider::anthropic::acp::protocol",
            Level::TRACE,
            "an SDK message"
        );
    });

    assert_eq!(*levels.0.lock().unwrap(), vec![Level::DEBUG]);
}

#[test]
fn tracing_guard_exposes_temp_file_path_before_persisting() {
    let file = NamedUtf8TempFile::new().unwrap();
    let path = file.path().to_owned();
    let guard = TracingGuard {
        sink: Some(TraceSink::Temp(file)),
    };

    assert_eq!(guard.path(), Some(path.as_path()));
}

#[test]
fn tracing_guard_persist_returns_explicit_log_file_path() {
    // `--log-file <path>`: the file lives wherever the caller put it; persist
    // just hands the path back.
    let guard = TracingGuard {
        sink: Some(TraceSink::Path(Utf8PathBuf::from("/tmp/x.jsonl"))),
    };
    assert_eq!(guard.persist(), Some(Utf8PathBuf::from("/tmp/x.jsonl")));
}

#[test]
fn tracing_guard_persist_keeps_temp_file_on_disk() {
    // Without `--log-file`, persist disarms the temp file's delete-on-drop
    // and returns its path.
    let file = NamedUtf8TempFile::new().unwrap();
    let guard = TracingGuard {
        sink: Some(TraceSink::Temp(file)),
    };

    let path = guard.persist().unwrap();
    assert!(path.exists());
    fs::remove_file(path).unwrap();
}
