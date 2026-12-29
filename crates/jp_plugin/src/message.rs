//! Protocol message types for the JP plugin system.
//!
//! Messages are exchanged as JSON-lines (one JSON object per line) over stdin
//! (host→plugin) and stdout (plugin→host).

use std::num::NonZeroI64;

use camino::Utf8PathBuf;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::manifest::{Manifest, ManifestError};

/// Well-known JP directory paths.
///
/// Provided in the `init` message so plugins can locate JP data directories
/// without depending on platform-specific path resolution logic.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PathsInfo {
    /// User-local data directory.
    ///
    /// Platform-specific base directory for JP's persistent data:
    ///
    /// - Linux: `$XDG_DATA_HOME/jp` (typically `~/.local/share/jp`)
    /// - macOS: `~/Library/Application Support/jp`
    /// - Windows: `{FOLDERID_LocalAppData}\jp\data`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_data: Option<Utf8PathBuf>,

    /// User-global config directory.
    ///
    /// Where JP looks for global configuration files.
    /// May differ from `user_data` on Linux (XDG config vs data) and Windows
    /// (Roaming vs Local `AppData`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_config: Option<Utf8PathBuf>,

    /// User-local workspace storage directory.
    ///
    /// Per-workspace user data (e.g. local config overrides, session state).
    /// `None` if local storage is not configured for this workspace.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_workspace: Option<Utf8PathBuf>,
}

/// Messages sent from the host (`jp`) to the plugin.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostToPlugin {
    /// Sent immediately after spawning the plugin.
    Init(Box<InitMessage>),

    /// Response to `list_conversations`.
    Conversations(ConversationsResponse),

    /// Response to `read_events`.
    Events(EventsResponse),

    /// Response to `read_config`.
    Config(ConfigResponse),

    /// Response to `compose`.
    Composed(ComposeResponse),

    /// Response to `edit_files`: the editor has exited.
    Edited(EditedResponse),

    /// Successful completion of a request with no response payload.
    ///
    /// The answer to `archive_conversation` and `set_title`.
    /// A failure comes back as [`HostToPlugin::Error`] instead, naming which
    /// request it was.
    Done(DoneResponse),

    /// Response to `read_draft` and `write_draft`.
    Draft(DraftResponse),

    /// Response to `list_configs`.
    Configs(ConfigsResponse),

    /// Response to `list_roots`.
    Roots(RootsResponse),

    /// A delegated turn finished.
    QueryComplete(QueryCompleteResponse),

    /// Response to `compact`.
    Compacted(CompactedResponse),

    /// A conversation asked for by `query` with `new` exists.
    ///
    /// Sent as soon as it has been created and locked, before its first turn
    /// runs.
    /// A caller that only needs somewhere to send the user cannot wait for the
    /// turn: it can take minutes, and the conversation is usable immediately.
    ///
    /// The first of two replies to such a request; `query_complete` follows
    /// when the turn ends.
    Created(CreatedResponse),

    /// An error response to any plugin request.
    Error(ErrorResponse),

    /// Request plugin metadata (name, version, description, help text).
    ///
    /// Sent instead of `Init` when the host only needs the plugin's
    /// self-description (e.g. for `jp -h` or `jp <plugin> -h`).
    /// The plugin should respond with `PluginToHost::Describe` and exit.
    Describe,

    /// Graceful shutdown request (e.g. SIGINT/SIGTERM received).
    Shutdown,
}

impl HostToPlugin {
    /// The correlation ID of the request this message answers, if any.
    ///
    /// `None` covers an answer to a request that omitted its optional id, and a
    /// message that answers no request at all: `init`, `describe`, and
    /// `shutdown`.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Conversations(m) => m.id.as_deref(),
            Self::Events(m) => m.id.as_deref(),
            Self::Config(m) => m.id.as_deref(),
            Self::Composed(m) => m.id.as_deref(),
            Self::Edited(m) => m.id.as_deref(),
            Self::Done(m) => m.id.as_deref(),
            Self::Draft(m) => m.id.as_deref(),
            Self::Configs(m) => m.id.as_deref(),
            Self::Roots(m) => m.id.as_deref(),
            Self::QueryComplete(m) => m.id.as_deref(),
            Self::Compacted(m) => m.id.as_deref(),
            Self::Created(m) => m.id.as_deref(),
            Self::Error(m) => m.id.as_deref(),
            Self::Init(_) | Self::Describe | Self::Shutdown => None,
        }
    }
}

/// Messages sent from the plugin to the host (`jp`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginToHost {
    /// Acknowledge successful initialization, and state what the plugin needs.
    Ready(ReadyMessage),

    /// Request the live roots of the plugin's workspace.
    ListRoots(OptionalId),

    /// Request a list of conversations.
    ListConversations(RootRequest),

    /// Request events for a conversation.
    ReadEvents(ReadEventsRequest),

    /// Request the resolved config (or a subtree).
    ReadConfig(ReadConfigRequest),

    /// Ask the host to collect text from the user.
    Compose(ComposeRequest),

    /// Ask the host to open files in the user's editor.
    EditFiles(EditFilesRequest),

    /// Move a conversation to the archive.
    ArchiveConversation(ConversationRequest),

    /// Rename a conversation, or clear its name.
    SetTitle(SetTitleRequest),

    /// Read a conversation's query draft.
    ReadDraft(ConversationRequest),

    /// Replace a conversation's query draft.
    WriteDraft(WriteDraftRequest),

    /// List the configurations a query can name.
    ListConfigs(RootRequest),

    /// Ask the host to run a turn on a conversation.
    Query(QueryRequest),

    /// Ask the host to change what a running turn is doing.
    Interrupt(InterruptRequest),

    /// Ask the host to compact a conversation.
    Compact(CompactRequest),

    /// Print user-facing output through JP's printer.
    Print(PrintMessage),

    /// Emit a structured log message.
    Log(LogMessage),

    /// Respond with plugin metadata.
    Describe(DescribeResponse),

    /// Answer the tool call `init` carried.
    ToolOutcome(ToolOutcomeMessage),

    /// Signal that the plugin is done.
    Exit(ExitMessage),
}

impl PluginToHost {
    /// The correlation ID this message carries, if any.
    ///
    /// `None` covers two cases that need no distinguishing here: a request that
    /// omitted its optional id, and a message that is not a request at all.
    /// Neither has an answer to correlate.
    ///
    /// Exists so a host can answer a request it could not otherwise inspect,
    /// notably when handling it failed and the failure has to be reported
    /// against the right request rather than sent into the void for the plugin
    /// to time out on.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::ListRoots(m) => m.id.as_deref(),
            Self::ListConversations(m) | Self::ListConfigs(m) => m.id.as_deref(),
            Self::ReadEvents(m) => m.id.as_deref(),
            Self::ReadConfig(m) => m.id.as_deref(),
            Self::Compose(m) => m.id.as_deref(),
            Self::EditFiles(m) => m.id.as_deref(),
            Self::Query(m) => m.id.as_deref(),
            Self::ArchiveConversation(m) | Self::ReadDraft(m) => m.id.as_deref(),
            Self::SetTitle(m) => m.id.as_deref(),
            Self::WriteDraft(m) => m.id.as_deref(),
            Self::Interrupt(m) => m.id.as_deref(),
            Self::Compact(m) => m.id.as_deref(),

            // Not requests: nothing is waiting on an answer to any of these.
            Self::Ready(_)
            | Self::Print(_)
            | Self::Log(_)
            | Self::Describe(_)
            | Self::ToolOutcome(_)
            | Self::Exit(_) => None,
        }
    }
}

// --- Host-to-Plugin messages ---

/// How the host renders what it prints.
///
/// A plugin reads this to decide the shape of its own output, so `jp --format
/// json` reaches a plugin's listings the way it reaches the host's own commands
/// and a caller does not have to learn a separate flag per plugin.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OutputFormat {
    /// Plain text, with no ANSI colors and no unicode decoration.
    #[default]
    Text,

    /// Text with ANSI colors and unicode decoration.
    TextPretty,

    /// Compact JSON, one line per print.
    Json,

    /// Indented JSON.
    JsonPretty,
}

impl OutputFormat {
    /// Whether output should be machine-readable.
    #[must_use]
    pub const fn is_json(self) -> bool {
        matches!(self, Self::Json | Self::JsonPretty)
    }

    /// Whether JSON output should be indented.
    #[must_use]
    pub const fn is_json_pretty(self) -> bool {
        matches!(self, Self::JsonPretty)
    }

    /// Whether text output can carry ANSI colors and unicode decoration.
    #[must_use]
    pub const fn is_pretty(self) -> bool {
        matches!(self, Self::TextPretty)
    }
}

/// Who holds a conversation.
///
/// A conversation is locked for the length of a turn, so this says whether one
/// is running, and whether it is the reader's to interrupt.
/// A turn in another process can be waited for but not signalled from here.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LockState {
    /// Nobody.
    /// No turn is running.
    #[default]
    Free,

    /// A turn in another process.
    Elsewhere,

    /// A turn in the host answering this request.
    Here,
}

impl LockState {
    /// Whether no turn is running.
    ///
    /// Takes a reference because `skip_serializing_if` calls it with one.
    #[must_use]
    pub const fn is_free(&self) -> bool {
        matches!(self, Self::Free)
    }

    /// Whether a turn is running, wherever it is.
    #[must_use]
    pub const fn is_held(&self) -> bool {
        !self.is_free()
    }

    /// Whether the running turn can be interrupted through this connection.
    #[must_use]
    pub const fn is_here(&self) -> bool {
        matches!(self, Self::Here)
    }
}

/// The `init` message sent to the plugin on startup.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct InitMessage {
    /// Protocol version.
    /// Plugins should check compatibility.
    pub version: u32,

    /// Workspace information.
    pub workspace: WorkspaceInfo,

    /// Well-known JP directory paths.
    ///
    /// Allows plugins to locate user data, config, and workspace directories
    /// without platform-specific logic.
    #[serde(default)]
    pub paths: PathsInfo,

    /// The fully resolved `AppConfig` as JSON.
    pub config: Value,

    /// Plugin-specific options from the host configuration.
    ///
    /// Contains the `options` map from the plugin's `CommandPluginConfig`, if
    /// any.
    /// Empty when no options are configured.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub options: Map<String, Value>,

    /// Remaining CLI arguments after the subcommand name.
    #[serde(default)]
    pub args: Vec<String>,

    /// The host's log verbosity level (0 = error, 1 = warn, ..., 4 = trace).
    ///
    /// Plugins should use this to configure their own tracing subscriber so
    /// that stderr output matches the host's `-v` flags.
    #[serde(default)]
    pub log_level: u8,

    /// The shape the host's own output takes, resolved from `--format`.
    ///
    /// A plugin that prints listings or records should match it, so one flag
    /// governs the whole invocation.
    ///
    /// Reads as [`OutputFormat::Text`] when the host is old enough not to send
    /// it, which is the shape plugins printed before they could ask.
    /// That fallback is why this needs no protocol version of its own: there is
    /// nothing a plugin has to refuse to run without.
    #[serde(default)]
    pub output_format: OutputFormat,

    /// A tool call to answer, in place of running a command.
    ///
    /// Set when the assistant calls a tool whose source is
    /// `plugin.command.<plugin>`.
    /// The plugin answers with [`PluginToHost::ToolOutcome`], then `exit`, and
    /// `args` is empty.
    /// `options` carries the plugin's options as the query resolved them,
    /// including conversation config and `--cfg` overrides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<ToolCall>,
}

/// One attempt of a tool call the host routes to a plugin.
///
/// A tool that asks a question ends its attempt with a `needs_input` outcome.
/// The host runs the plugin again once the answer arrives, with the answers so
/// far in `answers`; the plugin is not kept running in between.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    /// What the call asks for: running the tool, or describing the call.
    #[serde(default)]
    pub action: ToolAction,

    /// The name the plugin knows the tool by.
    pub name: String,

    /// The arguments the assistant supplied, coerced to the tool's schema.
    #[serde(default)]
    pub arguments: Map<String, Value>,

    /// Answers to questions earlier attempts asked, keyed by question id.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub answers: Map<String, Value>,

    /// The tool's own `conversation.tools.<name>.options`.
    ///
    /// Distinct from [`InitMessage::options`], which belong to the plugin and
    /// are shared by every tool it serves.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub options: Map<String, Value>,

    /// The tool's compiled access grants, which the plugin must enforce.
    ///
    /// The same policy, in the same shape, that a local tool's command reads
    /// from `context.access`.
    /// Absent when the tool has no policy, which means unrestricted but
    /// workspace-confined filesystem access.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<Value>,

    /// The conversation the call belongs to, in the form JP prints.
    ///
    /// Empty for a call with no conversation behind it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub conversation: String,
}

/// Workspace metadata included in the `init` message.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceInfo {
    /// Absolute path to the workspace root.
    pub root: Utf8PathBuf,

    /// The root key of `root`, which names it in requests.
    ///
    /// The same key [`RootInfo::root_key`] carries for this root in a `roots`
    /// response.
    /// A plugin answering a tool call cannot send `list_roots`, so this is
    /// where it learns the key of the root the call runs in.
    ///
    /// Empty when the host predates protocol version 17.
    #[serde(default)]
    pub root_key: String,

    /// Absolute path to the `.jp` storage directory.
    pub storage: Utf8PathBuf,

    /// The workspace's globally unique ID.
    pub id: String,
}

/// Summary of a conversation, returned in `conversations` responses.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConversationSummary {
    /// The conversation ID (decisecond timestamp string).
    pub id: String,

    /// The conversation title, if any.
    pub title: Option<String>,

    /// When the conversation was last activated.
    pub last_activated_at: DateTime<Utc>,

    /// When the conversation was pinned, absent if it is not pinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_at: Option<DateTime<Utc>>,

    /// Number of events in the conversation.
    pub events_count: usize,
}

/// Response to `list_conversations`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConversationsResponse {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The list of conversations.
    pub data: Vec<ConversationSummary>,
}

/// Response to `read_events`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EventsResponse {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The conversation ID.
    pub conversation: String,

    /// Who holds this conversation, if anyone.
    ///
    /// Read from the conversation lock, which is the only authoritative answer:
    /// a transcript ending in a request looks identical whether a turn is
    /// running, was interrupted, or failed outright.
    #[serde(default, skip_serializing_if = "LockState::is_free")]
    pub lock: LockState,

    /// The conversation's title, if it has one.
    ///
    /// Saves a plugin from asking for the whole conversation list to label one
    /// conversation, which reads every conversation's metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,

    /// Serialized conversation events.
    pub data: Vec<Value>,
}

/// Response to `read_config`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConfigResponse {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The config path that was requested, if narrowed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,

    /// The config data.
    pub data: Value,
}

/// Successful completion of a request with no response payload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DoneResponse {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// A conversation's query draft.
///
/// The answer to both `read_draft` and `write_draft`, so a write reports back
/// what the draft now holds without a second read.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DraftResponse {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The conversation the draft belongs to.
    pub conversation: String,

    /// The draft's query text, empty when there is no draft.
    ///
    /// A draft composed in an editor also carries the active configuration and
    /// recent history below the message.
    /// That is not part of this field, and a `write_draft` replaces it with the
    /// text it is given.
    pub content: String,

    /// An opaque fingerprint of the stored draft, absent when there is no
    /// draft.
    ///
    /// Passed back in the next `write_draft` to say which version was edited.
    /// It covers the whole stored draft rather than `content` alone, so two
    /// drafts with the same query text can still be told apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,

    /// Whether a `write_draft` was refused because the draft had moved on.
    ///
    /// When true, `content` and `revision` describe what is on disk, not what
    /// was submitted, and the write did not happen.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub conflict: bool,
}

/// Replace a conversation's query draft.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WriteDraftRequest {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The root to find the conversation in; see [`RootRequest::root_key`].
    #[serde(default)]
    pub root_key: String,

    /// The conversation the draft belongs to.
    pub conversation: String,

    /// The new query text.
    /// Empty removes the draft.
    pub content: String,

    /// The `revision` the edit was based on, from an earlier draft response.
    ///
    /// Absent means "there was no draft when I started".
    /// A mismatch against what is on disk is refused rather than overwritten.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

/// Ask the host to run a turn on a conversation.
///
/// The host owns the agent loop: it locks the conversation, appends the
/// request, calls the provider, runs whatever tools the assistant asks for, and
/// persists the result.
/// A plugin doing this itself would need the user's credentials, the tool
/// registry, and the MCP servers, and would end up a second implementation of
/// the turn loop.
///
/// The host answers with [`HostToPlugin::QueryComplete`] once the turn has
/// finished, or [`HostToPlugin::Error`] if it could not be started.
/// A turn runs for as long as the assistant needs, so a plugin awaiting the
/// reply should allow minutes, not seconds.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QueryRequest {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The root to run the turn in; see [`RootRequest::root_key`].
    ///
    /// The turn reads the root's configuration files, runs its tools and MCP
    /// servers in the root's directory, and stores the conversation through the
    /// root.
    #[serde(default)]
    pub root_key: String,

    /// The conversation to add the turn to.
    ///
    /// Ignored when `new` is set, which makes the host create one.
    #[serde(default)]
    pub conversation: String,

    /// What the user said.
    pub content: String,

    /// Start a new conversation rather than adding to an existing one.
    ///
    /// The host replies twice: [`HostToPlugin::Created`] as soon as the
    /// conversation exists, carrying the id it assigned, then
    /// [`HostToPlugin::QueryComplete`] when the turn ends.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub new: bool,

    /// A title for a conversation created by this request.
    ///
    /// Left unset, the conversation stays untitled: a delegated turn does not
    /// run the title generator that `jp query` starts for a new conversation.
    /// A caller that wants one named names it here.
    /// Ignored without `new`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,

    /// Configurations to layer over what this turn would otherwise run under,
    /// as `--cfg` takes them.
    ///
    /// Not scoped to the turn.
    /// The host records the difference as a config event, so the choice holds
    /// for the turns after it and the stream carries the reason, which is what
    /// `jp q --cfg` does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cfg: Vec<String>,

    /// A JSON Schema the assistant's response has to match.
    ///
    /// The provider is asked for structured output, as `jp query --schema`
    /// does, and [`HostToPlugin::QueryComplete`] carries the parsed response in
    /// `data`.
    /// A turn that ends without one is reported as an error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<Map<String, Value>>,

    /// Make a conversation created by this request temporary, expiring this
    /// long after it is created.
    ///
    /// Takes a duration the way `jp query --tmp` does, e.g. `5m` or `1h`; `0s`
    /// expires it at once.
    /// An expired conversation is removed by the next `jp` run that finds it
    /// and no session has it active.
    /// Requires `new`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<String>,
}

/// Ask the host to add compactions to a conversation.
///
/// Answered with [`HostToPlugin::Compacted`] once every compaction is stored,
/// or with [`HostToPlugin::Error`], in which case none is stored.
/// A compaction that generates a summary calls a model, so this can take as
/// long as a turn.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CompactRequest {
    /// Optional request correlation ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The root to find the conversation in; see [`RootRequest::root_key`].
    #[serde(default)]
    pub root_key: String,

    /// The conversation to compact.
    pub conversation: String,

    /// Compactions to apply in order; each is stored as one compaction event.
    pub compactions: Vec<Compaction>,
}

/// One compaction of a range of turns.
///
/// Turn indices are 1-based from the start of the conversation or negative from
/// the end (`-1` is the last turn).
/// Both bounds are inclusive, and `0` is rejected.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Compaction {
    /// First turn in the range (inclusive).
    pub from: NonZeroI64,

    /// Last turn in the range (inclusive).
    pub to: NonZeroI64,

    /// Strip reasoning from the turns in range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningCompaction>,

    /// Strip or omit tool calls in the range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<ToolCallsCompaction>,

    /// Replace the turns in range with a summary.
    ///
    /// Takes precedence over `reasoning` and `tool_calls` for the turns it
    /// covers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<SummaryCompaction>,
}

/// Strip reasoning blocks.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReasoningCompaction {
    /// Strip only blocks larger than this many bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over_bytes: Option<u64>,
}

/// Strip or omit tool calls.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ToolCallsCompaction {
    pub mode: ToolCallsMode,

    /// Compact only items larger than this byte threshold.
    /// For `strip` modes, the request and response are measured separately; for
    /// `omit`, their combined size is measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over_bytes: Option<u64>,
}

/// How to compact tool calls in the selected range.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallsMode {
    /// Clear request arguments and replace the response with a status line.
    Strip,

    /// Clear request arguments only.
    StripRequests,

    /// Replace the response with a status line only.
    StripResponses,

    /// Remove the tool call request and response.
    Omit,
}

/// Summary policy for a compacted turn range.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SummaryCompaction {
    /// Verbatim summary text.
    Text(String),

    /// Generate a summary of the turns in range using an LLM.
    Generate(GenerateSummary),
}

/// Options for LLM-generated compaction summaries.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GenerateSummary {
    /// Model to summarize with (an alias or `provider/name` ID).
    ///
    /// Defaults to the conversation's assistant model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,

    /// Custom instructions that replace the default summarizer prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,

    /// Supplementary guidance appended to the summarizer prompt (e.g. "focus on
    /// the decisions").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
}

/// Response to `compact`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CompactedResponse {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The conversation that was compacted.
    pub conversation: String,

    /// Stored compactions, in request order.
    pub compactions: Vec<StoredCompaction>,
}

/// A stored compaction with resolved 1-based turn bounds.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredCompaction {
    /// 1-based start turn (inclusive).
    pub from: u64,

    /// 1-based end turn (inclusive).
    pub to: u64,

    /// Whether reasoning is stripped.
    pub reasoning: bool,

    /// Tool call compaction mode, if any.
    #[serde(default)]
    pub tool_calls: Option<ToolCallsMode>,

    /// Source of the summary replacing the range, if any.
    #[serde(default)]
    pub summary: Option<SummarySource>,
}

/// Source of a stored compaction summary.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SummarySource {
    /// Provided verbatim in the request.
    Text,

    /// Generated by a model.
    Generated,
}

/// Ask the host to change what a running turn is doing.
///
/// Reaches the turn the way the terminal's Ctrl-C menu does, with the choice
/// already made: `stop` keeps what the assistant has produced and ends the
/// turn, `abort` discards it, and `reply` interrupts the assistant and answers
/// it without leaving the turn.
///
/// A repeat re-asks the same turn.
/// It does not escalate the way a terminal's second and third Ctrl-C do, since
/// cancelling the host's shutdown token or exiting the process is not something
/// a request naming one conversation should reach.
///
/// With `id` set, answered once the turn has acted on it, with
/// [`HostToPlugin::Done`], or with [`HostToPlugin::Error`] when it could not:
/// there was no turn left to reach, or the turn ended before acting on it.
/// That is how a client tells "interrupted" from "it had already finished"
/// without guessing from a timeout.
/// Without an `id` it stays fire-and-forget.
/// The outcome of the turn itself still arrives as the reply to the original
/// `query`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct InterruptRequest {
    /// Optional request correlation ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The conversation whose turn to reach.
    ///
    /// Required, and not a convenience: a host can be running several turns at
    /// once, so there is no "the" turn to infer.
    /// No root is named with it: a conversation runs one turn at a time,
    /// whichever root the turn was started in.
    pub conversation: String,

    /// What the turn should do.
    ///
    /// Defaults to `stop`.
    #[serde(default)]
    pub action: InterruptAction,

    /// What to say to the assistant, for `reply`.
    ///
    /// Required by `reply` and ignored by every other action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

impl InterruptRequest {
    /// Stop the turn running on `conversation`.
    #[must_use]
    pub fn stop(conversation: String) -> Self {
        Self {
            id: None,
            conversation,
            action: InterruptAction::Stop,
            content: None,
        }
    }

    /// Interrupt the turn running on `conversation` and answer it with
    /// `content`.
    #[must_use]
    pub fn reply(conversation: String, content: String) -> Self {
        Self {
            id: None,
            conversation,
            action: InterruptAction::Reply,
            content: Some(content),
        }
    }

    /// Correlate the answer to this request with `id`.
    #[must_use]
    pub fn with_id(mut self, id: String) -> Self {
        self.id = Some(id);
        self
    }
}

/// What an interrupt asks a running turn to do.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InterruptAction {
    /// Keep what the assistant has produced so far and end the turn.
    ///
    /// What a terminal user gets from `[s] Stop`.
    #[default]
    Stop,

    /// End the turn, discarding what the assistant produced since the last
    /// persisted boundary.
    ///
    /// What a terminal user gets from `[a] Abort`.
    Abort,

    /// Interrupt the assistant and answer it, staying in the same turn.
    ///
    /// What the assistant had produced so far is kept as context, `content`
    /// follows it as the user's next message, and the turn continues from
    /// there.
    /// What a terminal user gets from `[r] Reply`.
    Reply,
}

/// Response to `query`, sent when the turn ends.
///
/// Carries no transcript: the events are persisted, and the plugin reads them
/// back with [`PluginToHost::ReadEvents`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QueryCompleteResponse {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The conversation the turn ran on.
    pub conversation: String,

    /// How the turn ended.
    ///
    /// Hosts older than protocol version 15 omit this field, which deserializes
    /// as [`QueryOutcome::Finished`].
    #[serde(default)]
    pub outcome: QueryOutcome,

    /// The assistant's structured response, present when the request carried a
    /// `schema`.
    ///
    /// A response of `null` arrives as `Some(Value::Null)`; only an absent
    /// field reads as `None`.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub data: Option<Value>,

    /// The last message text the assistant wrote in the turn.
    ///
    /// Absent when the turn holds none, as when it was stopped before the
    /// assistant wrote anything, or answered only with structured data.
    /// Hosts older than protocol version 16 never send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

/// How a delegated turn ended.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QueryOutcome {
    /// The assistant completed its response without interruption.
    #[default]
    Finished,

    /// The turn was stopped and any partial response was persisted.
    ///
    /// A stop can come from the plugin's own `interrupt` request or from an
    /// external interrupt such as Ctrl-C at the host's terminal.
    Stopped,

    /// The turn was aborted and any unpersisted partial response was discarded.
    Aborted,
}

/// The conversation a `query` with `new` created.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CreatedResponse {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The id the host assigned, which the caller has no other way to learn.
    pub conversation: String,
}

/// A root of the plugin's workspace: one checkout of it on disk.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RootInfo {
    /// The key that names this root in requests.
    ///
    /// Stable for as long as the root stays at `path`, so it is what a plugin
    /// stores to remember a root.
    pub root_key: String,

    /// The name of the root's directory, for showing to people.
    ///
    /// Not unique: two roots in different parent directories can share it.
    pub name: String,

    /// Absolute path to the root, for reading and writing its files and running
    /// commands in it.
    ///
    /// For use while the plugin runs.
    /// A path stored in a file names a directory on one machine, so a plugin
    /// stores `root_key` instead.
    pub path: Utf8PathBuf,
}

/// Response to `list_roots`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RootsResponse {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The live roots of the plugin's workspace, most recently used first.
    ///
    /// Holds the plugin's own root, whose key `init` carries.
    pub data: Vec<RootInfo>,
}

/// One configuration a query can name.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConfigEntry {
    /// What to pass to select it, e.g. `skill/rfd`.
    pub segment: String,

    /// The directories above it, e.g. `skill`.
    /// Empty at the top level.
    pub namespace: String,

    /// The last part of the segment, e.g. `rfd`.
    pub name: String,
}

/// Response to `list_configs`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConfigsResponse {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// Every selectable configuration, sorted by segment.
    pub data: Vec<ConfigEntry>,
}

/// An error response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ErrorResponse {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The type of the failed request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,

    /// Human-readable error message.
    pub message: String,
}

// --- Plugin-to-Host messages ---

/// The plugin's answer to `init`.
///
/// Carrying the required protocol version here rather than leaving each plugin
/// to check for itself means the host can refuse a plugin it is too old to
/// serve, and a plugin cannot forget to ask: the field has no Rust default, so
/// it has to be named at every construction site.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReadyMessage {
    /// The lowest protocol version this plugin can work with.
    ///
    /// Absent on the wire, it reads as 1.
    /// That is an assumption about a plugin built before the field existed, not
    /// something the plugin said: such a plugin has no way to report what it
    /// needs, and may well need more than 1 — one built against protocol 2
    /// uses `compose` and still sends a bare `ready`.
    /// So this is the one mismatch the handshake cannot catch, and it surfaces
    /// later as a message the host cannot parse.
    #[serde(default = "legacy_protocol")]
    pub protocol: u32,
}

const fn legacy_protocol() -> u32 {
    1
}

/// A message with only an optional correlation ID.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct OptionalId {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// A request naming one root and nothing else.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RootRequest {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The root key of the root to act in, from `init` or a `roots` response.
    ///
    /// Required.
    /// It has a wire default only so the host can read a request without one
    /// and answer it with an error, where a message that fails to parse ends
    /// the plugin's session.
    #[serde(default)]
    pub root_key: String,
}

/// Request to read events for a conversation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReadEventsRequest {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The root to find the conversation in; see [`RootRequest::root_key`].
    #[serde(default)]
    pub root_key: String,

    /// The conversation ID.
    pub conversation: String,
}

/// A request naming one conversation in one root and nothing else.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConversationRequest {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The root to find the conversation in; see [`RootRequest::root_key`].
    #[serde(default)]
    pub root_key: String,

    /// The conversation to act on.
    pub conversation: String,
}

/// Rename a conversation, or clear its name.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SetTitleRequest {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The root to find the conversation in; see [`RootRequest::root_key`].
    #[serde(default)]
    pub root_key: String,

    /// The conversation to rename.
    pub conversation: String,

    /// The new title.
    ///
    /// Absent, or blank, clears it: the conversation is then eligible for a
    /// generated title again rather than being named the empty string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Request to read config.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReadConfigRequest {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The root whose configuration to read; see [`RootRequest::root_key`].
    #[serde(default)]
    pub root_key: String,

    /// Optional dot-separated path to narrow the config response.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,

    /// Read the configuration again before answering.
    ///
    /// The host repeats the load it ran at startup, for the root the request
    /// names: every config file and its `extends` chain, the environment, and
    /// the invocation's `--cfg` arguments.
    /// The fresh result answers this request and every later one for that root,
    /// so a plugin that runs for a long time can poll for changes without
    /// knowing where configuration lives.
    ///
    /// Without it, the answer is the root's configuration as last read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reload: bool,
}

/// Ask the host to collect text from the user.
///
/// Composition happens on the host rather than in the plugin because the host
/// owns both ends of it: a plugin's stdin carries this protocol, so it has no
/// terminal to read keys from, and only the host knows which editor the
/// `Ctrl+X` escape should open.
///
/// The host answers with [`HostToPlugin::Composed`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ComposeRequest {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// Rendered before the input, naming what is being asked for.
    pub message: String,

    /// What kind of input to collect.
    pub mode: ComposeMode,

    /// Help text rendered alongside the prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
}

/// What a [`ComposeRequest`] asks for.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ComposeMode {
    /// A single line, pre-filled with `default`.
    Line {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },

    /// A multi-line buffer seeded with `initial_text`, offering the `Ctrl+X`
    /// escape to the user's configured editor.
    Buffer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        initial_text: Option<String>,
    },

    /// One of a fixed set of choices.
    ///
    /// The response carries the chosen option's `value`, not its label.
    Select {
        options: Vec<ComposeOption>,

        /// The `value` to start the selection on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },

    /// Any number of a fixed set of choices.
    ///
    /// The response carries the chosen `value`s in [`ComposeResponse::values`].
    MultiSelect { options: Vec<ComposeOption> },
}

/// One choice in a [`ComposeMode::Select`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ComposeOption {
    /// What the plugin gets back when this is chosen.
    pub value: String,

    /// What the user reads.
    pub label: String,
}

/// Response to `compose`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ComposeResponse {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// What the user wrote, or the single value they chose.
    ///
    /// `None` when they cancelled, when there was no terminal to ask on, or
    /// when the request was a multi-select.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,

    /// The values chosen from a [`ComposeMode::MultiSelect`].
    ///
    /// Empty for every other mode, and for a cancelled or unanswerable one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
}

/// Ask the host to open files in the user's editor, and wait until it exits.
///
/// The editor runs on the host for the reason composition does: the host owns
/// the terminal, and knows which editor the configuration names (`editor.cmd`,
/// then the `JP_EDITOR`, `VISUAL`, and `EDITOR` variables).
///
/// The host answers with [`HostToPlugin::Edited`] once the editor exits, or
/// with an error when there is no terminal to open it on or no editor to open.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EditFilesRequest {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// The files to open, as absolute paths.
    pub paths: Vec<Utf8PathBuf>,
}

/// Response to `edit_files`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EditedResponse {
    /// Optional request correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,

    /// Whether the editor exited cleanly.
    ///
    /// `false` when it exited with an error, which is how most editors report
    /// an edit the user abandoned (`:cq` in Vim).
    /// The files may have been written either way; reading them back is the
    /// plugin's job.
    pub saved: bool,
}

/// Print user-facing output through JP's printer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PrintMessage {
    /// The text to print.
    pub text: String,

    /// Output channel (default: "content").
    #[serde(default = "default_channel")]
    pub channel: String,

    /// Text format (default: "plain").
    #[serde(default = "default_format")]
    pub format: String,

    /// Language hint for `code` format.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

/// A structured log message.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LogMessage {
    /// Log level: trace, debug, info, warn, error.
    pub level: String,

    /// The log message.
    pub message: String,

    /// Optional structured fields.
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub fields: serde_json::Map<String, Value>,
}

/// Plugin metadata returned in response to a `Describe` request.
///
/// Carries every field of the plugin's [`Manifest`], with the same meaning, and
/// what the host only needs from a plugin it has agreed to run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DescribeResponse {
    /// The fields the binary's manifest carries.
    #[serde(flatten)]
    pub manifest: Manifest,

    /// The plugin's name (e.g. "serve-web").
    pub name: String,

    /// Plugin version string.
    pub version: String,

    /// Full help text shown for `jp <plugin> -h`.
    pub help: String,

    /// Plugin author.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,

    /// Repository URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
}

impl DescribeResponse {
    /// Build the answer to `describe` from the plugin's embedded manifest line.
    ///
    /// `manifest` is the constant [`manifest!`] built.
    /// Reading the answer out of it means the two cannot disagree, and keeps
    /// the constant in the binary, where the host looks for it: a constant
    /// nothing reads can be dropped by the linker.
    ///
    /// # Errors
    ///
    /// Returns the [`ManifestError`] that makes the line unusable.
    ///
    /// [`manifest!`]: crate::manifest!
    pub fn from_manifest(
        manifest: &str,
        name: impl Into<String>,
        version: impl Into<String>,
        help: impl Into<String>,
    ) -> Result<Self, ManifestError> {
        // `black_box` keeps the optimizer from reading the constant at compile
        // time and emitting only the parts it needs.
        let manifest = Manifest::from_line(std::hint::black_box(manifest))?;

        Ok(Self {
            manifest,
            name: name.into(),
            version: version.into(),
            help: help.into(),
            author: None,
            repository: None,
        })
    }
}

/// What a tool call asks the plugin to do.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolAction {
    /// Run the tool.
    #[default]
    Run,

    /// Describe the call for the user, without running it.
    ///
    /// Sent for a tool configured with `style.parameters = "tool"`.
    /// The plugin answers with a `success` outcome whose content is shown
    /// verbatim above the call, and must not act on the arguments.
    FormatArguments,
}

/// The result of the tool call `init` carried.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolOutcomeMessage {
    /// What a local tool prints on stdout: a `success`, `error`, or
    /// `needs_input` outcome, in the shape `jp_tool::Outcome` serializes to.
    pub outcome: Value,
}

/// The plugin is done and wants JP to exit with this code.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExitMessage {
    /// The exit code.
    pub code: u8,

    /// Human-readable reason for a non-zero exit.
    ///
    /// When present and the code is non-zero, the host prints this to the user.
    /// Omit for successful exits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,

    /// Whether a non-zero code reports a result rather than a failure, as a
    /// check that found problems does.
    ///
    /// `jp` still exits with the code; it skips what it does only for a run
    /// that broke, such as keeping the trace log and naming where it went.
    /// Ignored with a code of 0, and by a `jp` that predates it, which treats
    /// the exit as a failure.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub expected: bool,
}

/// Wrap a field that is present on the wire, including `null`, in `Some`.
///
/// Only called when the key exists; `default` covers its absence.
fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

fn default_channel() -> String {
    "content".to_owned()
}

fn default_format() -> String {
    "plain".to_owned()
}

#[cfg(test)]
#[path = "message_tests.rs"]
mod tests;
