//! Signal transport backed by a `signal-cli` child process in JSON-RPC mode.
//!
//! `signal-cli -a <account> jsonRpc` reads requests from stdin and writes
//! responses and inbound message notifications as JSON lines on stdout
//! (`signal-cli-jsonrpc(5)`).
//! The transport forwards incoming messages to the bridge and sends replies and
//! typing indicators.
//! A message from a chat the bridge does not serve never reaches the bridge:
//! the reader drops it, removes the files `signal-cli` saved for it, and logs
//! only that a group or direct message was dropped.
//! That covers new messages, edits, and messages sent from other linked
//! devices; edits and messages sent from other linked devices are also ignored
//! in served chats.
//! `signal-cli` saves received attachments in its attachments directory, and a
//! message carries their paths; avatars, stickers, and stories are not
//! downloaded.
//! `signal-cli` runs with `--scrub-log`, which masks phone numbers, account
//! UUIDs, and group IDs in the log lines it writes to stderr, and the bridge
//! truncates attachment paths in those lines before logging them.
//!
//! Outbound JSON-RPC requests are fire-and-forget: if a send fails, the error
//! response is logged when it arrives on stdout.

use std::{
    borrow::Cow,
    env, fs,
    io::{self, BufRead, BufReader, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
};

use camino::{Utf8Component, Utf8Path, Utf8PathBuf};
use jp_plugin::log::{Level, fields};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

use crate::{
    lock,
    options::SignalOptions,
    served::{ChatKind, ChatOrigin, EnvelopeKind, EnvelopeMessage, ServedChats, sender},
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
    /// `signal.ignore_attachments` is enabled.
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
    /// Only messages from chats in `served` are forwarded to `inbound`.
    /// The channel closes when `signal-cli` exits, which stops the bridge.
    pub(crate) fn spawn(
        options: &SignalOptions,
        served: ServedChats,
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
                    let line = scrub_attachment_paths(&line).into_owned();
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

/// Build the CLI arguments for `signal-cli` in JSON-RPC mode with `--scrub-log`
/// enabled.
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
        kind: ChatKind,

        /// Saved attachment paths extracted by [`saved_files`].
        files: Vec<Utf8PathBuf>,
    },

    Failed(String),

    /// Non-message notification (receipt, typing indicator, sync event), an
    /// edit or a message sent from another device in a served chat, or a
    /// successful RPC response.
    Ignored,
}

/// Parse one line of `signal-cli` stdout for `account`, filtering against
/// `served`.
pub(crate) fn parse(line: &str, account: &Account, served: &ServedChats) -> Line {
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
    let Some(EnvelopeMessage {
        data,
        origin,
        kind: via,
    }) = EnvelopeMessage::extract(envelope)
    else {
        return Line::Ignored;
    };
    if !served.serves(&origin) {
        return Line::Dropped {
            kind: origin.kind(),
            files: account
                .attachments
                .as_deref()
                .map_or_default(|dir| saved_files(data, dir)),
        };
    }
    if via != EnvelopeKind::Message {
        return Line::Ignored;
    }

    message(envelope, data, origin, account).map_or(Line::Ignored, Line::Message)
}

/// Extract an [`Inbound`] message from `data` and `envelope` if it contains
/// text or attachments.
fn message(
    envelope: &Value,
    data: &Value,
    origin: ChatOrigin,
    account: &Account,
) -> Option<Inbound> {
    let own_ids = &account.ids;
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
        ChatOrigin::Group(group) => Chat::Group(group),
        ChatOrigin::Direct(_) => Chat::Direct(sender.first()?.clone()),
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
/// under `account.attachments` via [`attachment_path`].
///
/// Attachment paths are `None` when `account.attachments` is `None`.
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
            path: account
                .attachments
                .as_deref()
                .and_then(|dir| field(attachment, "id").and_then(|id| attachment_path(dir, &id))),
        })
        .collect()
}

/// JSON Pointer pairs `(array_path, id_path)` for every list in a `dataMessage`
/// where `signal-cli` records saved attachment IDs.
const ATTACHMENT_POINTERS: [(&str, &str); 4] = [
    ("/attachments", "/id"),
    ("/previews", "/image/id"),
    ("/quote/attachments", "/thumbnail/id"),
    ("/contacts", "/avatar/attachment/id"),
];

/// Collect every file `signal-cli` saved in `dir` for `data`: attachments, link
/// preview images, thumbnails of quoted attachments, and avatars of shared
/// contacts.
///
/// Entries whose `id` is rejected by [`attachment_path`] are skipped.
fn saved_files(data: &Value, dir: &Utf8Path) -> Vec<Utf8PathBuf> {
    ATTACHMENT_POINTERS
        .iter()
        .flat_map(|(list, id)| {
            data.pointer(list)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(move |item| item.pointer(id).and_then(Value::as_str))
        })
        .filter_map(|id| attachment_path(dir, id))
        .collect()
}

/// Resolve `id` as a single file name inside `dir`, returning `None` if `id` is
/// not a safe relative file name.
///
/// `signal-cli` names saved files using the server attachment ID plus the
/// original file extension, which may contain spaces or Unicode characters.
/// Rejects empty names, leading dots, path separators, and NUL bytes so the
/// resolved path cannot escape `dir`.
fn attachment_path(dir: &Utf8Path, id: &str) -> Option<Utf8PathBuf> {
    let mut components = Utf8Path::new(id).components();
    let single = !id.starts_with('.')
        && !id.contains(['/', '\\', '\0'])
        && matches!(
            (components.next(), components.next()),
            (Some(Utf8Component::Normal(_)), None)
        );

    single.then(|| dir.join(id))
}

/// Truncate `line` immediately after an `attachments/` directory segment so
/// attachment file names are not logged.
///
/// `signal-cli` saves attachments under `<data dir>/attachments` and logs the
/// full path when a download fails.
/// Matching the `attachments/` segment catches the path regardless of where the
/// data directory is located.
fn scrub_attachment_paths(line: &str) -> Cow<'_, str> {
    let truncate_at = ["attachments/", "attachments\\"]
        .iter()
        .filter_map(|dir| line.find(dir).map(|at| at + dir.len()))
        .min();

    match truncate_at {
        Some(end) => Cow::Owned(format!("{}…", &line[..end])),
        None => Cow::Borrowed(line),
    }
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

/// Read `signal-cli` stdout lines and forward messages from chats in `served`
/// to `inbound` until EOF.
///
/// Messages from unserved chats have their saved files removed and are logged
/// only by [`ChatKind`].
/// The first time none of a dropped message's files exist in
/// `account.attachments`, a warning notes that `signal.attachments_dir` may
/// need to be configured.
fn read_messages(
    reader: impl BufRead,
    account: &Account,
    served: &ServedChats,
    inbound: &mpsc::Sender<Inbound>,
    log: &Logger,
) {
    let mut warned = false;
    for line in reader.lines().map_while(Result::ok) {
        match parse(&line, account, served) {
            Line::Message(message) => {
                if inbound.blocking_send(message).is_err() {
                    return;
                }
            }
            Line::Dropped { kind, files } => {
                let found_count = remove_saved_files(&files, log);
                log(
                    Level::INFO,
                    "Dropped message from unserved chat.",
                    fields([("chat", kind.as_str().into())]),
                );
                if found_count == 0
                    && !files.is_empty()
                    && !warned
                    && let Some(dir) = &account.attachments
                {
                    warned = true;
                    log(
                        Level::WARN,
                        "None of the dropped message's attachments were found in the configured \
                         attachments directory. If signal-cli saves them elsewhere, set \
                         `signal.attachments_dir`.",
                        fields([("dir", dir.as_str().into())]),
                    );
                }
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

/// Remove each file in `files` and its `<file>.preview` sidecar, returning how
/// many of `files` existed on disk.
fn remove_saved_files(files: &[Utf8PathBuf], log: &Logger) -> usize {
    let mut found_count = 0;
    for file in files {
        found_count += usize::from(remove_file(file, log));
        remove_file(&Utf8PathBuf::from(format!("{file}.preview")), log);
    }

    found_count
}

/// Remove `path` and return whether it existed.
///
/// Logs failures without `path` so attachment file names do not enter the log.
fn remove_file(path: &Utf8Path, log: &Logger) -> bool {
    match fs::remove_file(path) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => {
            log(
                Level::WARN,
                "Failed to remove attachment from dropped message.",
                fields([("error", error.kind().to_string().into())]),
            );
            true
        }
    }
}

#[cfg(test)]
#[path = "signal_tests.rs"]
mod tests;
