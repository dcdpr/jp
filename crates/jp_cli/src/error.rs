use std::io;

use camino::Utf8PathBuf;
use jp_conversation::ConversationId;
use jp_mcp::server::http::EndpointError;
use url::Url;

use crate::{
    cmd,
    cmd::query::{StructuredDataError, tool::executor::ExecutorError},
};

pub(crate) type Result<T> = std::result::Result<T, Error>;

/// Render an error and its cause chain as a single line.
///
/// Some errors keep every actionable detail in their source chain and display
/// as a bare category on their own — `parse error` for a rejected `--cfg`
/// value, `builder error` for a rejected HTTP header — so stringifying only
/// the outermost error discards the reason.
pub(crate) fn error_chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut parts = vec![error.to_string()];
    let mut source = error.source();

    while let Some(error) = source {
        let message = error.to_string();
        // Wrappers that interpolate their source into their own Display
        // would otherwise repeat it verbatim.
        if !parts.last().is_some_and(|last| last.ends_with(&message)) {
            parts.push(message);
        }
        source = error.source();
    }

    parts.join(": ")
}

/// CLI Error types
#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("Command error")]
    Command(#[from] cmd::Error),

    #[error("Configuration error")]
    Config(#[from] jp_config::Error),

    #[error("unable to load configuration file")]
    ConfigLoader(#[from] jp_config::fs::ConfigLoaderError),

    #[error(transparent)]
    KeyValue(#[from] jp_config::assignment::KvAssignmentError),

    /// Missing config file.
    #[error("Config file not found: {path}")]
    MissingConfigFile {
        path: Utf8PathBuf,
        searched: Vec<Utf8PathBuf>,
    },

    #[error("CLI Config error: {0}")]
    CliConfig(String),

    #[error("Workspace error")]
    Workspace(#[from] jp_workspace::Error),

    #[error("Conversation error")]
    Conversation(#[from] jp_conversation::Error),

    #[error("MCP error")]
    Mcp(#[from] jp_mcp::Error),

    #[error(transparent)]
    McpEndpoint(#[from] EndpointError),

    /// The Host could not establish the provider's tool-dispatch contract.
    #[error("MCP Host control failed: {0}")]
    McpHost(#[source] ExecutorError),

    /// The Host lost its connection to the JP MCP Server mid-turn, so the turn
    /// ended with the calls it could not complete.
    #[error("Lost the connection to the JP MCP Server")]
    McpConnectionLost,

    #[error("LLM error")]
    Llm(#[from] jp_llm::Error),

    #[error("Credential store error")]
    Credentials(#[from] jp_credentials::StoreError),

    /// The inquiry model override (`conversation.inquiry.assistant.model`)
    /// could not be used.
    ///
    /// A dedicated variant so the failure is attributed to the override: the
    /// underlying LLM error (e.g. a missing API key environment variable) would
    /// otherwise be indistinguishable from a main-model failure and point the
    /// user at the wrong config.
    #[error("Inquiry model override '{model}' is unusable")]
    InquiryModelOverride {
        model: String,
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    /// A per-question inquiry model override (a `QuestionTarget::Assistant`
    /// model under `conversation.tools.<tool>.questions.<id>`) could not be
    /// used.
    ///
    /// A dedicated variant so the failure is attributed to the specific tool
    /// question: the underlying LLM error (e.g. a missing API key environment
    /// variable) would otherwise be indistinguishable from a main-model failure
    /// and point the user at the wrong config.
    #[error("Inquiry model override for question '{question}' of tool '{tool}' is unusable")]
    InquiryQuestionModelOverride {
        tool: String,
        question: String,
        model: String,
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    /// Reading an `@path` argument value from disk failed.
    ///
    /// The path and the underlying cause are both in the message because clap
    /// renders a value-parser failure through `Display` alone and never walks
    /// the cause chain.
    #[error("cannot read '{path}': {source}")]
    ArgFile { path: String, source: io::Error },

    #[error("{0} not found: {1}")]
    NotFound(&'static str, String),

    #[error("IO error")]
    Io(#[from] io::Error),

    #[error("URL error")]
    Url(#[from] url::ParseError),

    #[error("Tool error")]
    Tool(#[from] jp_tool::Error),

    #[error("Syntax highlighting error")]
    SyntaxHighlight(#[from] syntect::Error),

    #[error("Attachment error: {0}")]
    Attachment(String),

    /// An attachment handler failed while processing `uri`.
    ///
    /// Keeps the boxed source so its full cause chain can be rendered, and the
    /// URI so the user can see which attachment failed.
    #[error("Attachment error for {uri}")]
    AttachmentFailed {
        uri: Url,
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    /// The conversation referenced by a `jp://` attachment has been archived or
    /// deleted from the workspace.
    /// Surfaced as its own variant so query-time loaders can warn and skip dead
    /// references rather than abort the whole query.
    #[error("Attachment conversation '{id}' not found")]
    AttachmentConversationMissing { id: ConversationId, uri: Url },

    #[error("Editor error: {0}")]
    Editor(String),

    #[error("Missing editor")]
    MissingEditor,

    /// `suggestion` names what the caller can do instead, and differs per
    /// command: a query has text to send without an editor, an explicit edit
    /// has nothing to fall back to.
    #[error("Editor unavailable in a non-interactive invocation")]
    NonInteractiveEditor { suggestion: &'static str },

    #[error("Task error: {0}")]
    Task(Box<dyn std::error::Error + Send + Sync>),

    #[error("Template error")]
    Template(#[from] minijinja::Error),

    #[error("Undefined template variable: {0}")]
    TemplateUndefinedVariable(String),

    #[error("JSON error")]
    Json(#[from] serde_json::Error),

    #[error("TOML error")]
    Toml(#[from] toml::de::Error),

    #[error("Cannot locate binary: {0}")]
    Which(#[from] which::Error),

    #[error("Unknown model: {}", .model)]
    UnknownModel {
        model: String,
        available: Vec<String>,
    },

    #[error("Model ID error")]
    ModelId(#[from] jp_config::model::id::ModelIdConfigError),

    /// A command requires a model, but no configuration layer sets
    /// `assistant.model.id`.
    #[error("No model configured")]
    MissingModel(#[from] jp_config::model::id::MissingModelError),

    // TODO: we should not have this error variant.
    #[error("Failed to inquire")]
    Inquire(#[from] inquire::error::InquireError),

    #[error("Failed to write to buffer")]
    Fmt(#[from] std::fmt::Error),

    #[error("Invalid schema: {0}")]
    Schema(String),

    #[error("No structured output: {0}")]
    StructuredData(StructuredDataError),

    #[error("Timed out waiting for lock on conversation {0}")]
    LockTimeout(ConversationId),

    /// The interactive picker ran and came back with nothing.
    ///
    /// The user declined it, or submitted a multi-select without choosing
    /// anything.
    /// Distinct from [`NoConversationTarget`]: the grammar was used correctly
    /// and the picker did appear, so re-teaching the keywords is noise.
    ///
    /// [`NoConversationTarget`]: Self::NoConversationTarget
    #[error("No conversation selected")]
    NoConversationSelected,

    /// No conversation could be resolved, and the picker was unavailable.
    ///
    /// The flags mirror what the failing command accepts, so the keyword help
    /// printed alongside describes that command rather than the union of every
    /// command's grammar.
    #[error("No conversation targeted")]
    NoConversationTarget {
        session: bool,
        multi: bool,
        allow_new: bool,
    },

    #[error("Cannot start a new conversation together with --fork, --replay, or --id")]
    NewConflictsWithTarget,

    /// The user requested conversation target help.
    #[error("target help")]
    TargetHelp { session: bool, multi: bool },

    #[error("Compaction error: {0}")]
    Compaction(String),

    /// The compaction rules and turn selection together named no turn.
    ///
    /// Names the conversation and its size, and nothing else.
    /// The bounds that came up empty are usually config the user never typed (a
    /// rule's `keep_first` / `keep_last`), so naming them as a range would read
    /// as a range they asked for.
    /// A malformed range they did type is rejected earlier, by
    /// [`crate::cmd::turn_selection::TurnSelection::check_turn_range`].
    ///
    /// The id matters because one invocation can name several conversations,
    /// and the whole run is refused when any of them would compact nothing.
    #[error(
        "No turns to compact in conversation {id}, the selection resolves to 0 of its {turns} \
         turns."
    )]
    NothingToCompact { id: ConversationId, turns: usize },

    /// A summary range would have to grow over text that cannot be re-derived.
    ///
    /// Turn numbers are 1-based, as displayed.
    #[error(
        "Summary for turns {from}..{to} overlaps an existing summary covering turns \
         {required_from}..{required_to}"
    )]
    SummaryOverlap {
        /// Whether the summary being created is the verbatim one.
        ///
        /// `false` means a generated summary is blocked by verbatim text
        /// already covering part of the range.
        authored: bool,
        from: usize,
        to: usize,
        required_from: usize,
        required_to: usize,
    },

    #[error("Label error: {0}")]
    Label(String),

    /// The summarizer produced no usable summary.
    ///
    /// A dedicated variant so the failure names the model that produced
    /// nothing: a refusal or a token-limited stream is a property of the model,
    /// not of the compaction range, and the fix is to point the summarizer at a
    /// different model.
    #[error("Summarization failed for {model}: {reason}")]
    Summarize { model: String, reason: String },

    /// Title generation produced no usable title.
    ///
    /// A dedicated variant so the failure names the model that produced
    /// nothing: a refusal or a schema the model couldn't satisfy is a property
    /// of the model, not of the conversation, and the fix is to point
    /// `conversation.title.generate.model` somewhere else.
    #[error("Title generation failed for {model}: {reason}")]
    TitleGeneration { model: String, reason: String },
}

#[cfg(test)]
#[path = "error_tests.rs"]
mod tests;
