//! Replay of a recorded ACP conversation: reading a recording, and the
//! [`Recorded`] transport that answers JP from it.

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    sync::{Arc, Mutex, PoisonError},
};

use futures::{FutureExt as _, future::BoxFuture};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader};

use crate::provider::anthropic::acp::{
    ADAPTER_VERSION, CLAUDE_VERSION,
    cassette::{Framed, fixture},
    rpc::{Handler, RpcError, Side, Tap, drive},
    transport::{Foreground, Transport},
};

/// Read `<name>.jsonl`, or explain which recording is missing.
///
/// # Errors
///
/// Returns an error when the file is absent, unreadable, holds a line that is
/// not a framed message, or was recorded against a release other than the
/// pinned one (see [`check_versions`]).
pub(crate) fn read(name: &str) -> Result<Vec<Framed>, String> {
    let path = fixture(name);
    let contents = fs::read_to_string(&path)
        .map_err(|error| format!("Recording not found at {}: {error}", path.display()))?;

    let script = parse(&contents).map_err(|error| format!("{}: {error}", path.display()))?;
    check_versions(&script).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(script)
}

/// Check that a recording matches the pinned adapter and Claude Code versions.
///
/// The adapter reports its version in every `initialize` response, so a
/// recording without one is rejected.
/// Claude Code reports its version in the `system/init` SDK message, which is
/// only sent after a prompt; recordings without that message are checked
/// against the adapter version alone.
///
/// # Errors
///
/// Returns an error if either version differs from the pinned release, or if
/// the adapter version is missing.
pub(crate) fn check_versions(script: &[Framed]) -> Result<(), String> {
    let mut adapter_seen = false;
    for entry in script.iter().filter(|entry| entry.from == Side::Agent) {
        let recorded = [
            (
                entry.message.pointer("/result/agentInfo/version"),
                "claude-agent-acp",
                ADAPTER_VERSION,
            ),
            (
                entry.message.pointer("/params/message/claude_code_version"),
                "Claude Code",
                CLAUDE_VERSION,
            ),
        ];
        for (version, name, pinned) in recorded {
            let Some(version) = version.and_then(Value::as_str) else {
                continue;
            };
            if version != pinned {
                return Err(format!(
                    "recorded with {name} {version}, but JP pins {pinned}; record it again with \
                     `RECORD=1`"
                ));
            }
            adapter_seen |= name == "claude-agent-acp";
        }
    }

    if !adapter_seen {
        return Err("no `initialize` answer reports the adapter version".to_owned());
    }
    Ok(())
}

/// Split a recording into one script per connection, in connection order.
///
/// A query opens a connection per request, so a recording of one query holds
/// several.
/// Each script keeps its messages in the order they were recorded.
pub(crate) fn connections(script: Vec<Framed>) -> Vec<Vec<Framed>> {
    let mut grouped: BTreeMap<usize, Vec<Framed>> = BTreeMap::new();
    for entry in script {
        grouped.entry(entry.connection).or_default().push(entry);
    }

    grouped.into_values().collect()
}

/// Parse a recording, one framed message per non-empty line.
///
/// # Errors
///
/// Returns the offending line number when a line is not a framed message.
pub(crate) fn parse(contents: &str) -> Result<Vec<Framed>, String> {
    contents
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(index, line)| {
            serde_json::from_str(line)
                .map_err(|error| format!("line {}: not a framed message: {error}", index + 1))
        })
        .collect()
}

/// Answers JP from a recording, over an in-memory pipe.
///
/// Consumes one recorded JP message for each message JP sends, checking that
/// their methods agree, then writes back every agent message the recording
/// places before JP's next one.
/// An answer to one of JP's requests carries the live request's id rather than
/// the recorded one, since a replayed run allocates its own.
///
/// A recording that stops agreeing with what JP sends ends the connection and
/// reports where, rather than letting JP wait for an answer that is never
/// coming.
pub(crate) struct Recorded(pub(crate) Vec<Framed>);

impl Transport for Recorded {
    fn connect(
        self: Box<Self>,
        handler: Handler,
        foreground: Foreground,
    ) -> BoxFuture<'static, Result<(), RpcError>> {
        let (jp_writes, agent_reads) = tokio::io::duplex(1 << 16);
        let (agent_writes, jp_reads) = tokio::io::duplex(1 << 16);
        let divergence: Arc<Mutex<Option<String>>> = Arc::default();
        let reported = divergence.clone();

        tokio::spawn(async move {
            if let Err(reason) = serve(self.0, agent_reads, agent_writes).await {
                *divergence.lock().unwrap_or_else(PoisonError::into_inner) = Some(reason);
            }
        });

        drive(jp_writes, jp_reads, Tap::none(), handler, foreground)
            .map(move |result| {
                // The divergence is the cause; whatever JP reported is the
                // symptom of a pipe that closed underneath it.
                match reported
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take()
                {
                    Some(reason) => Err(RpcError::into_internal_error(reason)),
                    None => result,
                }
            })
            .boxed()
    }
}

/// Answer JP from the recording until it stops sending or the script runs out.
///
/// # Errors
///
/// Returns the point at which the recording stopped describing what JP sent.
async fn serve<R, W>(script: Vec<Framed>, reads: R, mut writes: W) -> Result<(), String>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut lines = BufReader::new(reads).lines();
    let mut cursor = flush(&script, 0, &HashMap::new(), &mut writes).await?;
    let mut ids: HashMap<i64, Value> = HashMap::new();

    while let Ok(Some(line)) = lines.next_line().await {
        let live: Value = serde_json::from_str(&line)
            .map_err(|error| format!("JP sent a line that is not JSON: {error}"))?;

        let Some(recorded) = script.get(cursor) else {
            return Err(format!(
                "JP sent {} after the recording ended",
                describe(&live)
            ));
        };
        if recorded.from != Side::Jp {
            return Err(format!(
                "the recording expects the agent to speak next, but JP sent {}",
                describe(&live)
            ));
        }
        if method(&recorded.message) != method(&live) {
            return Err(format!(
                "the recording has {} where JP sent {}",
                describe(&recorded.message),
                describe(&live)
            ));
        }
        if let (Some(recorded), Some(live)) = (
            recorded.message.get("id").and_then(Value::as_i64),
            live.get("id").cloned(),
        ) {
            ids.insert(recorded, live);
        }

        cursor = flush(&script, cursor + 1, &ids, &mut writes).await?;
    }

    Ok(())
}

/// Write every agent message from `cursor` up to JP's next one.
async fn flush<W: AsyncWrite + Unpin>(
    script: &[Framed],
    mut cursor: usize,
    ids: &HashMap<i64, Value>,
    writes: &mut W,
) -> Result<usize, String> {
    while let Some(entry) = script.get(cursor).filter(|entry| entry.from == Side::Agent) {
        let mut message = entry.message.clone();
        // An answer to one of JP's requests: no method, and an id JP chose.
        if method(&message).is_none()
            && let Some(recorded) = message.get("id").and_then(Value::as_i64)
            && let Some(live) = ids.get(&recorded)
        {
            message["id"] = live.clone();
        }

        let mut line = serde_json::to_vec(&message).expect("a recorded message is JSON");
        line.push(b'\n');
        writes
            .write_all(&line)
            .await
            .map_err(|error| format!("could not replay {}: {error}", describe(&message)))?;
        // The caller is waiting on this message and will send nothing more
        // until it arrives, so a buffered writer has to be emptied rather than
        // left to fill. Neither writer used today buffers.
        writes
            .flush()
            .await
            .map_err(|error| format!("could not replay {}: {error}", describe(&message)))?;
        cursor += 1;
    }

    Ok(cursor)
}

/// The JSON-RPC method, when a message has one.
fn method(message: &Value) -> Option<&str> {
    message.get("method").and_then(Value::as_str)
}

/// Name a message the way a divergence report should: by method, or by the
/// request it answers.
fn describe(message: &Value) -> String {
    match method(message) {
        Some(method) => format!("`{method}`"),
        None => match message.get("id") {
            Some(id) => format!("an answer to request {id}"),
            None => "a message with neither method nor id".to_owned(),
        },
    }
}
