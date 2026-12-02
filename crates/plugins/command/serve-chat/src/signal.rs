//! Signal transport backed by a `signal-cli` child process in JSON-RPC mode.
//!
//! `signal-cli -a <account> jsonRpc` reads requests from stdin and writes
//! responses and inbound message notifications as JSON lines on stdout
//! (`signal-cli-jsonrpc(5)`).
//! The transport forwards incoming messages to the bridge and sends replies and
//! typing indicators.
//! A message from a chat the bridge does not serve never reaches the bridge:
//! the reader drops it, removes its saved attachments, and logs only that a
//! group or direct message was dropped.
//! `signal-cli` saves received attachments in its attachments directory, and a
//! message carries their paths; avatars, stickers, and stories are not
//! downloaded.
//! `signal-cli` runs with `--scrub-log`, which masks phone numbers, account
//! UUIDs, and group IDs in the log lines it writes to stderr.
//!
//! Outbound JSON-RPC requests are fire-and-forget: if a send fails, the error
//! response is logged when it arrives on stdout.

use std::{
    env, fs,
    io::{self, BufRead, BufReader, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
};

use camino::Utf8PathBuf;
use jp_plugin::log::{Level, fields};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

use crate::{
    lock,
    options::SignalOptions,
    served::{Kind, Origin, Served, sender},
    text::{chunks, styled},
    transport::{Attachment, Chat, Inbound, Outbox},
};

/// Maximum UTF-8 bytes of styled text per outbound Signal message before
/// splitting.
///
/// Signal converts message bodies over 2,000 bytes into file attachments, which
/// some clients do not render inline.
const MAX_MESSAGE: usize = 1800;

/// Logs an event: its level, its static message, and its fields.
pub(crate) type Logger = Arc<dyn Fn(Level, &'static str, Map<String, Value>) + Send + Sync>;

/// Identifiers and attachment directory for the bridge's Signal account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Account {
    /// Account phone number and UUID used to detect mentions of and replies to
    /// the bridge.
    pub ids: Vec<String>,

    /// Directory where `signal-cli` saves received attachments, or `None` when
    /// it saves none (`signal.ignore_attachments`).
    pub attachments: Option<Utf8PathBuf>,
}

impl Account {
    fn new(options: &SignalOptions) -> Result<Self, String> {
        let attachments = if options.ignore_attachments {
            None
        } else {
            let dir = options
                .attachments_dir
                .clone()
                .or_else(default_attachments_dir)
                .ok_or(
                    "Neither `XDG_DATA_HOME` nor `HOME` is set, so where `signal-cli` saves \
                     attachments is unknown; set `signal.attachments_dir`.",
                )?;
            Some(dir)
        };

        Ok(Self {
            ids: options.own_ids(),
            attachments,
        })
    }
}

/// `signal-cli`'s default attachments directory, under its data directory.
fn default_attachments_dir() -> Option<Utf8PathBuf> {
    let non_empty = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
    let data = non_empty("XDG_DATA_HOME")
        .map(Utf8PathBuf::from)
        .or_else(|| non_empty("HOME").map(|home| Utf8PathBuf::from(home).join(".local/share")))?;

    Some(data.join("signal-cli/attachments"))
}

/// Handle to the `signal-cli` child process; kills and reaps the child on drop.
pub(crate) struct SignalProcess {
    child: Child,
}

impl Drop for SignalProcess {
    fn drop(&mut self) {
        drop(self.child.kill());
        drop(self.child.wait());
    }
}

/// Outbox implementation that writes JSON-RPC requests to `signal-cli`'s stdin.
pub(crate) struct Signal {
    stdin: Mutex<ChildStdin>,
    next_id: AtomicU64,
    log: Logger,
}

impl Signal {
    /// Spawn `signal-cli` and background reader threads for its stdout and
    /// stderr.
    ///
    /// Only messages from chats in `served` are sent on `inbound`, which closes
    /// when `signal-cli` exits and so stops the bridge.
    pub(crate) fn spawn(
        options: &SignalOptions,
        served: Served,
        log: Logger,
        inbound: mpsc::Sender<Inbound>,
    ) -> Result<(Arc<Self>, SignalProcess), String> {
        let account = Account::new(options)?;
        let mut child = Command::new(&options.command)
            .args(args(options))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("failed to start `{}`: {error}", options.command))?;

        // Piped above, so each is there; a `None` would be a bug in that setup.
        let missing = |pipe: &str| format!("`{}` started without its {pipe}", options.command);
        let stdin = child.stdin.take().ok_or_else(|| missing("stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| missing("stdout"))?;
        let stderr = child.stderr.take().ok_or_else(|| missing("stderr"))?;

        let reader_log = Arc::clone(&log);
        thread::Builder::new()
            .name("signal-reader".into())
            .spawn(move || {
                read_messages(
                    BufReader::new(stdout),
                    &account,
                    &served,
                    &inbound,
                    &reader_log,
                );
            })
            .map_err(|error| format!("failed to start the Signal reader: {error}"))?;

        let stderr_log = Arc::clone(&log);
        thread::Builder::new()
            .name("signal-stderr".into())
            .spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    stderr_log(
                        Level::INFO,
                        "signal-cli stderr.",
                        fields([("line", line.into())]),
                    );
                }
            })
            .map_err(|error| format!("failed to start the Signal log reader: {error}"))?;

        let signal = Arc::new(Self {
            stdin: Mutex::new(stdin),
            next_id: AtomicU64::new(1),
            log,
        });

        Ok((signal, SignalProcess { child }))
    }

    fn request(&self, method: &str, params: &Map<String, Value>) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let line = request(id, method, params);

        let mut stdin = lock(&self.stdin);
        if let Err(error) = writeln!(stdin, "{line}").and_then(|()| stdin.flush()) {
            (self.log)(
                Level::ERROR,
                "Failed to write to signal-cli.",
                fields([("error", error.to_string().into())]),
            );
        }
    }
}

impl Outbox for Signal {
    fn send(&self, chat: &Chat, markdown: &str) {
        for chunk in chunks(markdown, MAX_MESSAGE) {
            self.request("send", &send_params(chat, &chunk));
        }
    }

    fn typing(&self, chat: &Chat, on: bool) {
        let mut params = recipient(chat);
        if !on {
            params.insert("stop".to_owned(), Value::Bool(true));
        }
        self.request("sendTyping", &params);
    }
}

/// Arguments for `signal-cli`: the account in JSON-RPC mode, with sensitive
/// identifiers scrubbed from its log.
pub(crate) fn args(options: &SignalOptions) -> Vec<String> {
    let mut args: Vec<String> = [
        "--scrub-log",
        "-a",
        &options.account,
        "jsonRpc",
        "--ignore-avatars",
        "--ignore-stickers",
        "--ignore-stories",
        "--send-read-receipts",
    ]
    .map(ToOwned::to_owned)
    .to_vec();
    if options.ignore_attachments {
        args.push("--ignore-attachments".to_owned());
    }

    args
}

/// Format a JSON-RPC 2.0 request line.
pub(crate) fn request(id: u64, method: &str, params: &Map<String, Value>) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id.to_string(),
        "method": method,
        "params": params,
    })
    .to_string()
}

/// Build the recipient parameter (`recipient` or `groupId`) for `chat`.
fn recipient(chat: &Chat) -> Map<String, Value> {
    let mut params = Map::new();
    match chat {
        Chat::Direct(account) => {
            params.insert("recipient".to_owned(), json!([account]));
        }
        Chat::Group(group) => {
            params.insert("groupId".to_owned(), json!(group));
        }
    }

    params
}

/// Build `send` request parameters for `chat` with `markdown` converted to
/// Signal styles.
pub(crate) fn send_params(chat: &Chat, markdown: &str) -> Map<String, Value> {
    let styled = styled(markdown);
    let mut params = recipient(chat);
    params.insert("message".to_owned(), Value::String(styled.text));
    if !styled.styles.is_empty() {
        params.insert("textStyle".to_owned(), json!(styled.styles));
    }

    params
}

/// Parsed event from a single line of `signal-cli` stdout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Line {
    Message(Inbound),

    /// A message from a chat the bridge does not serve.
    Dropped {
        kind: Kind,

        /// Where `signal-cli` saved the message's attachments.
        files: Vec<Utf8PathBuf>,
    },

    Failed(String),

    /// Non-message notification (receipt, typing indicator, sync event) or a
    /// successful RPC response.
    Ignored,
}

/// Parse one line of `signal-cli` stdout, received by `account` for the chats
/// in `served`.
pub(crate) fn parse(line: &str, account: &Account, served: &Served) -> Line {
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return Line::Ignored;
    };

    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown error");
        return Line::Failed(message.to_owned());
    }

    if value.get("method").and_then(Value::as_str) != Some("receive") {
        return Line::Ignored;
    }
    let params = value.get("params");
    let envelope = params
        .and_then(|params| params.get("envelope"))
        .or_else(|| params.and_then(|params| params.pointer("/result/envelope")));

    let Some(envelope) = envelope else {
        return Line::Ignored;
    };
    let Some(origin) = Origin::of(envelope) else {
        return Line::Ignored;
    };
    if !served.serves(&origin) {
        return Line::Dropped {
            kind: origin.kind(),
            files: envelope
                .get("dataMessage")
                .map_or_default(|data| attachments(data, account))
                .into_iter()
                .filter_map(|attachment| attachment.path)
                .collect(),
        };
    }

    message(envelope, origin, account).map_or(Line::Ignored, Line::Message)
}

/// Extract an [`Inbound`] message from `origin` out of a `signal-cli`
/// `envelope`, if it contains a `dataMessage` with text or attachments.
fn message(envelope: &Value, origin: Origin, account: &Account) -> Option<Inbound> {
    let own_ids = &account.ids;
    let data = envelope.get("dataMessage")?;
    let raw = data
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mentions = data
        .get("mentions")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let (text, mentioned) = resolve_mentions(raw, mentions, own_ids);
    let replied = data
        .get("quote")
        .is_some_and(|quote| is_own(quote, "authorNumber", "authorUuid", own_ids));
    let attachments = attachments(data, account);
    if text.trim().is_empty() && attachments.is_empty() {
        return None;
    }

    let sender = sender(envelope);
    let chat = match origin {
        Origin::Group(group) => Chat::Group(group),
        Origin::Direct(_) => Chat::Direct(sender.first()?.clone()),
    };

    Some(Inbound {
        chat,
        sender,
        name: field(envelope, "sourceName"),
        addressed: mentioned || replied,
        text,
        attachments,
    })
}

/// Extract attachments from a `dataMessage`, resolving each local file path
/// under `account.attachments`.
///
/// `signal-cli` names saved files after the attachment `id` (ASCII
/// alphanumerics, `_`, `.`, and `-`).
/// Any `id` with other characters or a leading `.` is rejected so paths cannot
/// escape the attachments directory.
/// No attachment has a path when `signal-cli` saves none.
fn attachments(data: &Value, account: &Account) -> Vec<Attachment> {
    let Some(attachments) = data.get("attachments").and_then(Value::as_array) else {
        return vec![];
    };

    attachments
        .iter()
        .map(|attachment| Attachment {
            content_type: field(attachment, "contentType")
                .unwrap_or_else(|| "application/octet-stream".to_owned()),
            name: field(attachment, "filename"),
            path: account.attachments.as_ref().and_then(|dir| {
                field(attachment, "id")
                    .filter(|id| is_file_name(id))
                    .map(|id| dir.join(id))
            }),
        })
        .collect()
}

/// Return whether `id` is a safe `signal-cli` attachment filename.
fn is_file_name(id: &str) -> bool {
    !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn field(envelope: &Value, name: &str) -> Option<String> {
    envelope
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

/// Return whether the `number` or `uuid` field of `value` matches any ID in
/// `own_ids`.
fn is_own(value: &Value, number: &str, uuid: &str, own_ids: &[String]) -> bool {
    [number, uuid]
        .into_iter()
        .filter_map(|field| value.get(field).and_then(Value::as_str))
        .any(|id| own_ids.iter().any(|own| own == id))
}

/// Replace Signal mention placeholders in `text`, and report whether any
/// mention targets `own_ids`.
///
/// Signal encodes each mention in the message body as a `U+FFFC` placeholder
/// accompanied by a `{start, length, number, uuid}` entry measured in UTF-16
/// code units.
/// Mentions of the bridge's own account are stripped (the caller marks the
/// message with `(to you)` via `Inbound::addressed`); mentions of other
/// accounts are rendered as `@<number>`, or `@someone` when only a UUID is
/// present.
fn resolve_mentions(text: &str, mentions: &[Value], own_ids: &[String]) -> (String, bool) {
    let mut units: Vec<u16> = text.encode_utf16().collect();
    let mut spans: Vec<(usize, usize, &Value)> = mentions
        .iter()
        .filter_map(|mention| {
            let start = usize::try_from(mention.get("start")?.as_u64()?).ok()?;
            let length = usize::try_from(mention.get("length")?.as_u64()?).ok()?;
            Some((start, length, mention))
        })
        .collect();
    // Splice in reverse offset order so earlier UTF-16 indices remain valid.
    spans.sort_by_key(|(start, ..)| std::cmp::Reverse(*start));

    let mut mentioned = false;
    for (start, length, mention) in spans {
        let Some(end) = start.checked_add(length).filter(|end| *end <= units.len()) else {
            continue;
        };

        let replacement = if is_own(mention, "number", "uuid", own_ids) {
            mentioned = true;
            String::new()
        } else {
            match mention.get("number").and_then(Value::as_str) {
                Some(number) => format!("@{number}"),
                None => "@someone".to_owned(),
            }
        };
        units.splice(start..end, replacement.encode_utf16());
    }

    (String::from_utf16_lossy(&units), mentioned)
}

/// Read `signal-cli` stdout lines and forward messages from the chats in
/// `served` to `inbound` until EOF.
///
/// A message from any other chat is logged by its kind alone, and its saved
/// attachments are removed.
fn read_messages(
    reader: impl BufRead,
    account: &Account,
    served: &Served,
    inbound: &mpsc::Sender<Inbound>,
    log: &Logger,
) {
    for line in reader.lines().map_while(Result::ok) {
        match parse(&line, account, served) {
            Line::Message(message) => {
                if inbound.blocking_send(message).is_err() {
                    return;
                }
            }
            Line::Dropped { kind, files } => {
                remove(&files, log);
                log(
                    Level::INFO,
                    "Dropped message from unserved chat.",
                    fields([("chat", kind.key().into())]),
                );
            }
            Line::Failed(error) => log(
                Level::WARN,
                "signal-cli request failed.",
                fields([("error", error.into())]),
            ),
            Line::Ignored => {}
        }
    }

    log(Level::ERROR, "signal-cli exited.", Map::new());
}

/// Remove each saved attachment in `files`, and the preview `signal-cli` saves
/// beside it as `<file>.preview`.
///
/// A file that is already gone is not an error.
/// A failed removal is logged without the path, which names the attachment.
fn remove(files: &[Utf8PathBuf], log: &Logger) {
    for file in files {
        for path in [file.clone(), Utf8PathBuf::from(format!("{file}.preview"))] {
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => log(
                    Level::WARN,
                    "Failed to remove an attachment of a dropped message.",
                    fields([("error", error.kind().to_string().into())]),
                ),
            }
        }
    }
}

#[cfg(test)]
#[path = "signal_tests.rs"]
mod tests;
