//! Replay of a recorded ACP conversation: reading a recording, the [`Recorded`]
//! transport that answers JP from it, and the [`Record`] and [`Replay`]
//! connectors the recorded provider suite reaches Claude Code through.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use camino::Utf8Path;
use futures::{FutureExt as _, future::BoxFuture};
use jp_config::assistant::request::CachePolicy;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader};
use uuid::Uuid;

use crate::{
    provider::anthropic::acp::{
        ADAPTER_VERSION, CLAUDE_VERSION, Error,
        cassette::{Framed, SENSITIVE, fixture, parent, recorder},
        options,
        protocol::SdkNotification,
        rpc::{Handler, RpcError, Side, Tap, drive},
        schema::agent_method,
        transcript::PreparedRequest,
        transport::{
            Connection, Connector, Foreground, NativeArtifact, Spawned, Transport, launch,
        },
    },
    query::QueryContext,
};

/// Read `<name>.jsonl`, or explain which recording is missing.
///
/// # Errors
///
/// See [`read_at`].
pub(crate) fn read(name: &str) -> Result<Vec<Framed>, String> {
    read_at(&fixture(name))
}

/// Read the recording at `path`, or explain why it cannot be read.
///
/// # Errors
///
/// Returns an error when the file is absent, unreadable, holds a line that is
/// not a framed message, or was recorded against a release other than the
/// pinned one (see [`check_versions`]).
pub(crate) fn read_at(path: &Path) -> Result<Vec<Framed>, String> {
    let contents = fs::read_to_string(path)
        .map_err(|error| format!("Recording not found at {}: {error}", path.display()))?;

    let script = parse(&contents).map_err(|error| format!("{}: {error}", path.display()))?;
    check_versions(&script).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(script)
}

/// The session a recorded connection resumed, when it resumed one.
///
/// Read back out of the `session/load` JP sent, which is the only place the id
/// appears before the agent starts answering.
pub(crate) fn recorded_session(script: &[Framed]) -> Option<Uuid> {
    script
        .iter()
        .find(|entry| entry.message["method"] == json!(agent_method::SESSION_LOAD))
        .and_then(|entry| entry.message["params"]["sessionId"].as_str())
        .and_then(|id| id.parse().ok())
}

/// The SDK's user messages: where each `tool_result` the agent got back is
/// reported.
const SDK_USER: &str = "user";

/// The tool results a recorded agent received, by tool call ID.
///
/// Read from the SDK's user messages, which carry each `tool_result` the agent
/// got back from the tool host: `Err` for one reported as an error.
/// Text blocks of one result are joined with newlines.
pub(crate) fn tool_results(frames: &[Framed]) -> HashMap<String, Result<String, String>> {
    frames
        .iter()
        .filter(|frame| {
            frame.from == Side::Agent && method(&frame.message) == Some(SdkNotification::METHOD)
        })
        .map(|frame| &frame.message["params"]["message"])
        .filter(|message| message["type"] == SDK_USER)
        .filter_map(|message| message["message"]["content"].as_array())
        .flatten()
        .filter(|block| block["type"] == "tool_result")
        .filter_map(|block| {
            let id = block["tool_use_id"].as_str()?;
            let text = match &block["content"] {
                Value::String(text) => text.clone(),
                Value::Array(parts) => parts
                    .iter()
                    .filter_map(|part| part["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            };
            let result = if block["is_error"] == true {
                Err(text)
            } else {
                Ok(text)
            };
            Some((id.to_owned(), result))
        })
        .collect()
}

/// Each connection's prepared request, as a test snapshots it, in the order the
/// connections opened.
pub(crate) type PreparedLog = Arc<Mutex<Vec<Value>>>;

/// Everything JP prepared for one connection, as a recorded test snapshots it.
///
/// Base64 data is replaced with its length: an attached image would otherwise
/// fill the snapshot, and the file it comes from is a fixture that does not
/// change between runs.
fn snapshot(prepared: &PreparedRequest) -> Value {
    let mut value = json!({
        "model": prepared.model.to_string(),
        "system_prompt": prepared.system_prompt,
        "history": prepared.history,
        "prompt": prepared.prompt,
        "max_tokens": prepared.max_tokens,
        "thinking": prepared.thinking,
        "effort": prepared.effort,
        "schema": prepared.schema,
    });
    elide_base64(&mut value);
    value
}

/// Replace the `data` of every base64 source with its length.
fn elide_base64(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            if fields.get("type").and_then(Value::as_str) == Some("base64")
                && let Some(Value::String(data)) = fields.get("data")
            {
                let elided = format!("<{} base64 characters>", data.len());
                fields.insert("data".to_owned(), elided.into());
            }
            fields.values_mut().for_each(elide_base64);
        }
        Value::Array(items) => items.iter_mut().for_each(elide_base64),
        _ => {}
    }
}

/// Reaches the installed adapter, recording every connection into one file.
#[derive(Debug)]
pub(crate) struct Record {
    pub(crate) path: PathBuf,
    pub(crate) prepared: PreparedLog,
}

impl Connector for Record {
    fn connect(
        &self,
        prepared: &PreparedRequest,
        context: &QueryContext,
        cache: CachePolicy,
        login: Option<&Utf8Path>,
    ) -> Result<Connection, Error> {
        let launch = launch(prepared, context, cache, login)?;
        self.prepared
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(snapshot(prepared));

        Ok(Connection {
            artifact: launch.artifact,
            environment: launch.environment,
            transport: Box::new(Spawned {
                command: launch.command,
                tap: recorder(&self.path),
            }),
        })
    }
}

/// Answers each connection from the next one a recording holds.
///
/// Spawns nothing and touches neither the network nor the Claude directory.
/// The transcript is not written, because nothing reads one, and a connection
/// adopts the recording's session id: JP drops every SDK notification whose
/// session is not the one it opened.
#[derive(Debug)]
pub(crate) struct Replay {
    path: PathBuf,
    connections: Mutex<VecDeque<Vec<Framed>>>,
    prepared: PreparedLog,
}

impl Replay {
    /// Read the recording at `path`.
    ///
    /// # Errors
    ///
    /// Returns an error when the recording is missing or malformed.
    pub(crate) fn open(path: &Path, prepared: PreparedLog) -> Result<Self, String> {
        Ok(Self {
            path: path.to_owned(),
            connections: Mutex::new(connections(read_at(path)?).into()),
            prepared,
        })
    }
}

impl Connector for Replay {
    fn connect(
        &self,
        prepared: &PreparedRequest,
        _context: &QueryContext,
        cache: CachePolicy,
        _login: Option<&Utf8Path>,
    ) -> Result<Connection, Error> {
        let script = self
            .connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
            .ok_or_else(|| {
                Error::Protocol(RpcError::into_internal_error(format!(
                    "{} holds no further connection",
                    self.path.display()
                )))
            })?;
        self.prepared
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(snapshot(prepared));

        Ok(Connection {
            artifact: NativeArtifact::resume(recorded_session(&script)),
            environment: options::environment(prepared, cache),
            transport: Box::new(Recorded(script)),
        })
    }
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
/// the two agree once [`comparable`] has set aside what differs between runs,
/// then writes back every agent message the recording places before JP's next
/// one.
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
        if let Some((at, recorded, sent)) =
            difference(&comparable(&recorded.message), &comparable(&live), "")
        {
            return Err(format!(
                "JP's {} differs from the recording at `{at}`: recorded {recorded}, sent {sent}",
                describe(&live).trim_start_matches("an ")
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

/// Values in JP's messages that depend on which login recorded them.
///
/// A recording signs in through a named login and a replay through none, so
/// these are present in one and absent from the other.
const LOGIN_ENVIRONMENT: &[&[&str]] = &[&[
    "params",
    "_meta",
    "claudeCode",
    "options",
    "env",
    "CLAUDE_CODE_PROJECT_DIR_NAME",
]];

/// A message JP sent, without what differs between a recording and a replay of
/// the same request.
///
/// Leaves out the id JP gives its own requests, the values [`SENSITIVE`]
/// redacts, and the login environment, and replaces each MCP server's address:
/// the tool host listens on a port picked per run, and a replay points the
/// agent at one nothing answers.
pub(crate) fn comparable(message: &Value) -> Value {
    let mut message = message.clone();
    if method(&message).is_some()
        && let Some(fields) = message.as_object_mut()
    {
        fields.remove("id");
    }
    for path in SENSITIVE.iter().chain(LOGIN_ENVIRONMENT) {
        remove(&mut message, path);
    }
    if let Some(servers) = message
        .pointer_mut("/params/mcpServers")
        .and_then(Value::as_array_mut)
    {
        for server in servers {
            if let Some(url) = server.get_mut("url") {
                *url = Value::from("<tool host>");
            }
        }
    }

    message
}

/// Remove the value at `path`, if the message has one there.
fn remove(message: &mut Value, path: &[&str]) {
    if let Some((node, leaf)) = parent(message, path)
        && let Some(fields) = node.as_object_mut()
    {
        fields.remove(leaf);
    }
}

/// The first place two values disagree: its JSON pointer, and the value each
/// side holds there.
///
/// A key one side lacks reads as `null`, so an omitted `params` matches a
/// `null` one.
pub(crate) fn difference(
    recorded: &Value,
    sent: &Value,
    at: &str,
) -> Option<(String, Value, Value)> {
    match (recorded, sent) {
        (Value::Object(recorded), Value::Object(sent)) => {
            let keys: BTreeSet<&String> = recorded.keys().chain(sent.keys()).collect();
            keys.into_iter().find_map(|key| {
                let at = format!("{at}/{}", key.replace('~', "~0").replace('/', "~1"));
                difference(
                    recorded.get(key).unwrap_or(&Value::Null),
                    sent.get(key).unwrap_or(&Value::Null),
                    &at,
                )
            })
        }
        (Value::Array(recorded), Value::Array(sent)) if recorded.len() == sent.len() => recorded
            .iter()
            .zip(sent)
            .enumerate()
            .find_map(|(index, (recorded, sent))| {
                difference(recorded, sent, &format!("{at}/{index}"))
            }),
        _ if recorded == sent => None,
        _ => Some((at.to_owned(), recorded.clone(), sent.clone())),
    }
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
