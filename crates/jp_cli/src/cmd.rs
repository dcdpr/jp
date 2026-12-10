mod attachment;
pub(crate) mod compact_flag;
mod config;
mod conversation;
pub(crate) mod conversation_id;
pub(crate) mod doctor;
mod init;
pub(crate) mod label;
mod lock;
pub(crate) mod plugin;
mod provider;
pub(crate) mod query;
pub(crate) mod target;
pub(crate) mod time;
pub(crate) mod turn_selection;
pub(crate) mod workspace;

use std::{fmt, iter, num::NonZeroU8};

use camino::Utf8Path;
use clap::{ArgMatches, Command, error::ErrorKind, value_parser};
use crossterm::style::Stylize as _;
use jp_config::{AppConfig, PartialAppConfig, model::id::MissingModelError};
use jp_conversation::ConversationId;
use jp_printer::Printer;
use jp_workspace::Workspace;
use serde_json::Value;
pub(crate) use target::ConversationLoadRequest;

use super::cmd::conversation_id::format_target_help;
use crate::{
    Ctx, Globals, Spelling,
    bootstrap::WorkspaceRequirement,
    cli::{
        CommandArgs,
        flag::{ArgPrompts, Parsed, SettleError, Settled, Stage},
    },
    ctx::IntoPartialAppConfig,
};

/// A `jp` subcommand and its arguments, decided as far as `S` says.
#[derive(Debug)]
pub(crate) enum Commands<S: Stage = Settled> {
    Init(init::Init),
    Config(config::Config),
    Query(query::Query<S>),
    Attachment(attachment::Attachment),
    AttachmentAdd(attachment::add::Add),
    Conversation(conversation::Conversation),
    Plugin(plugin::PluginManagement),
    Workspace(workspace::Workspace),
    Provider(provider::Provider),
    Doctor(doctor::Doctor),

    /// A command a plugin provides (`jp-<name>` on `$PATH` or in the registry):
    /// its name, then its arguments.
    External(Vec<String>),
}

/// A subcommand named `name`, declaring the arguments of `T` and described in
/// help by `about`.
fn mounted<T: CommandArgs>(name: &'static str, about: Option<&'static str>) -> Command {
    T::augment(Command::new(name)).about(about)
}

impl Commands<Parsed> {
    /// Mount every subcommand on `cmd`.
    ///
    /// Any other first word names a plugin's command.
    pub(crate) fn augment(cmd: Command) -> Command {
        cmd.disable_help_subcommand(true)
            .allow_external_subcommands(true)
            .external_subcommand_value_parser(value_parser!(String))
            .subcommand(mounted::<init::Init>(
                "init",
                Some("Initialize a new workspace"),
            ))
            .subcommand(
                mounted::<config::Config>("config", Some("Configuration management"))
                    .visible_alias("cfg"),
            )
            .subcommand(
                query::Query::augment(Command::new("query"))
                    .about("Query the assistant")
                    .visible_alias("q"),
            )
            .subcommand(
                mounted::<attachment::Attachment>("attachment", Some("Manage attachments"))
                    .visible_alias("a")
                    .alias("attachments"),
            )
            // TODO: Remove once we have proper customizable "command aliases".
            .subcommand(mounted::<attachment::add::Add>("aa", None).hide(true))
            .subcommand(
                mounted::<conversation::Conversation>("conversation", Some("Manage conversations"))
                    .visible_alias("c")
                    .alias("conversations"),
            )
            .subcommand(mounted::<plugin::PluginManagement>(
                "plugin",
                Some("Manage plugins"),
            ))
            .subcommand(
                mounted::<workspace::Workspace>("workspace", Some("Manage workspaces"))
                    .visible_alias("w")
                    .alias("workspaces"),
            )
            .subcommand(mounted::<provider::Provider>(
                "provider",
                Some("Manage provider credentials"),
            ))
            .subcommand(mounted::<doctor::Doctor>(
                "doctor",
                Some("Report problems in the JP setup, and apply named fixes"),
            ))
    }

    /// Read the subcommand `matches` names, and its arguments.
    ///
    /// # Errors
    ///
    /// Returns an error when a subcommand's arguments cannot be read, or when
    /// no subcommand was given.
    pub(crate) fn from_matches(
        matches: &ArgMatches,
        spelling: &Spelling,
    ) -> Result<Self, clap::Error> {
        let Some((name, sub)) = matches.subcommand() else {
            return Err(clap::Error::raw(
                ErrorKind::MissingSubcommand,
                "A subcommand is required but one was not provided.\n",
            ));
        };

        Ok(match name {
            "init" => Self::Init(init::Init::from_matches(sub)?),
            "config" => Self::Config(config::Config::from_spelled_matches(sub, spelling)?),
            "query" => Self::Query(query::Query::from_matches(sub, spelling)?),
            "attachment" => Self::Attachment(attachment::Attachment::from_matches(sub)?),
            "aa" => Self::AttachmentAdd(attachment::add::Add::from_matches(sub)?),
            "conversation" => Self::Conversation(conversation::Conversation::from_spelled_matches(
                sub, spelling,
            )?),
            "plugin" => Self::Plugin(plugin::PluginManagement::from_matches(sub)?),
            "workspace" => Self::Workspace(workspace::Workspace::from_matches(sub)?),
            "provider" => Self::Provider(provider::Provider::from_matches(sub)?),
            "doctor" => Self::Doctor(doctor::Doctor::from_matches(sub)?),

            // Only a plugin's command carries the unnamed argument that clap
            // collects everything after an unknown subcommand into. Without
            // it, the name is one `augment` mounts and this match forgot.
            name => {
                let Ok(args) = sub.try_get_many::<String>("") else {
                    return Err(clap::Error::raw(
                        ErrorKind::InvalidSubcommand,
                        format!("`{name}` is a built-in command `jp` cannot read\n"),
                    ));
                };

                let args = args.into_iter().flatten().cloned();
                Self::External(iter::once(name.to_owned()).chain(args).collect())
            }
        })
    }

    /// Decide the arguments whose meaning depends on `config`, the
    /// configuration the command runs with before its own flags apply.
    ///
    /// `prompts` answers when an argument's meaning needs the user's
    /// confirmation.
    ///
    /// # Errors
    ///
    /// Returns an error when an argument needs confirming and is refused.
    pub(crate) fn settle(
        self,
        config: &PartialAppConfig,
        prompts: &ArgPrompts,
    ) -> Result<Commands, SettleError> {
        Ok(match self {
            Self::Query(args) => Commands::Query(args.settle(config, prompts)?),
            Self::Init(args) => Commands::Init(args),
            Self::Config(args) => Commands::Config(args),
            Self::Attachment(args) => Commands::Attachment(args),
            Self::AttachmentAdd(args) => Commands::AttachmentAdd(args),
            Self::Conversation(args) => Commands::Conversation(args),
            Self::Plugin(args) => Commands::Plugin(args),
            Self::Workspace(args) => Commands::Workspace(args),
            Self::Provider(args) => Commands::Provider(args),
            Self::Doctor(args) => Commands::Doctor(args),
            Self::External(args) => Commands::External(args),
        })
    }
}

impl Commands {
    pub(crate) async fn run(
        self,
        ctx: &mut Ctx,
        handles: Vec<jp_workspace::ConversationHandle>,
        start_new: bool,
    ) -> Output {
        debug_assert!(
            !start_new || matches!(self, Commands::Query(_)),
            "only `query` resolves the picker's start-new choice"
        );
        match self {
            Commands::Query(args) => {
                debug_assert!(handles.len() < 2, "Query commands use 0 or 1 handle");
                Box::pin(args.run(ctx, handles.into_iter().next(), start_new)).await
            }
            Commands::Config(args) => args.run(ctx, handles).await,
            Commands::Conversation(args) => args.run(ctx, handles).await,
            Commands::Attachment(args) => args.run(ctx, handles).await,
            Commands::AttachmentAdd(args) => args.run(ctx, handles).await,
            Commands::External(args) => plugin::dispatch::run_external(&args, ctx).await,
            Commands::Plugin(args) => {
                let interactive = crate::stdin_interactive(ctx.term.args.no_interactive);
                args.run(&ctx.printer, interactive, &ctx.config()).await
            }
            Commands::Provider(args) => {
                args.run(&ctx.printer, &ctx.config(), ctx.term.args.no_interactive)
                    .await
            }
            Commands::Init(_) | Commands::Workspace(_) | Commands::Doctor(_) => {
                unreachable!("handled before workspace initialization")
            }
        }
    }

    /// Run a command that declared [`WorkspaceRequirement::Optional`] when no
    /// workspace was found, with the configuration resolved without one.
    pub(crate) async fn run_without_workspace(
        self,
        printer: &Printer,
        config: &AppConfig,
        globals: &Globals,
    ) -> Output {
        match self {
            Commands::Config(args) => args.run_without_workspace(printer, config),
            Commands::Plugin(args) => {
                let interactive = crate::stdin_interactive(globals.no_interactive);
                args.run(printer, interactive, config).await
            }
            Commands::Provider(args) => args.run(printer, config, globals.no_interactive).await,
            Commands::Query(_)
            | Commands::Init(_)
            | Commands::Attachment(_)
            | Commands::AttachmentAdd(_)
            | Commands::Conversation(_)
            | Commands::Workspace(_)
            | Commands::Doctor(_)
            | Commands::External(_) => {
                Err(format!("`jp {}` needs a workspace", self.name()).into())
            }
        }
    }
}

impl<S: Stage> Commands<S> {
    /// Declare what conversations this command needs and whether any should
    /// participate in the config loading pipeline.
    pub(crate) fn conversation_load_request(&self) -> ConversationLoadRequest {
        match self {
            Commands::Query(args) => args.conversation_load_request(),
            Commands::Config(args) => args.conversation_load_request(),
            Commands::Conversation(args) => args.conversation_load_request(),
            Commands::Attachment(args) => args.conversation_load_request(),
            Commands::AttachmentAdd(args) => args.conversation_load_request(),
            Commands::Init(_)
            | Commands::Plugin(_)
            | Commands::Provider(_)
            | Commands::Workspace(_)
            | Commands::Doctor(_)
            | Commands::External(_) => ConversationLoadRequest::none(),
        }
    }

    /// Declare what this command needs from the workspace bootstrap (RFD 087).
    ///
    /// The workspace-level analog of [`Self::conversation_load_request`]: the
    /// declaration drives the startup dispatch, so a command reaches exactly
    /// the pre-workspace work it asked for.
    pub(crate) fn workspace_requirement(&self) -> WorkspaceRequirement {
        match self {
            Commands::Init(_) => WorkspaceRequirement::None,
            // The credential store, plugin binaries, and the plugin registry
            // are user-global, so these run from anywhere; inside a workspace
            // they read its configuration, as every command does.
            Commands::Plugin(_) | Commands::Provider(_) => WorkspaceRequirement::Optional,
            Commands::Config(args) => args.workspace_requirement(),
            Commands::Workspace(_) => WorkspaceRequirement::Subject,
            Commands::Doctor(_) => WorkspaceRequirement::Diagnose,
            Commands::Query(_)
            | Commands::Conversation(_)
            | Commands::Attachment(_)
            | Commands::AttachmentAdd(_)
            | Commands::External(_) => WorkspaceRequirement::Load,
        }
    }

    /// The conversation's own configuration layer, and the paths it explicitly
    /// clears, for a command that reads one.
    ///
    /// # Errors
    ///
    /// Returns an error when the conversation's configuration cannot be read.
    pub(crate) fn apply_conversation_config(
        &self,
        workspace: &Workspace,
        partial: PartialAppConfig,
        handle: &jp_workspace::ConversationHandle,
    ) -> Result<(PartialAppConfig, Vec<String>), SettleError> {
        match self {
            Commands::Query(_) => query::conversation_config(workspace, partial, handle),
            Commands::Config(_)
            | Commands::Attachment(_)
            | Commands::AttachmentAdd(_)
            | Commands::Conversation(_)
            | Commands::Init(_)
            | Commands::Plugin(_)
            | Commands::Provider(_)
            | Commands::Workspace(_)
            | Commands::Doctor(_)
            | Commands::External(_) => Ok((partial, Vec::new())),
        }
    }

    /// Whether the interactive conversation picker should offer a "start a new
    /// conversation" item for this command.
    pub(crate) fn allows_new_from_picker(&self) -> bool {
        match self {
            Commands::Query(args) => args.allows_new_from_picker(),
            _ => false,
        }
    }

    pub(crate) fn name(&self) -> &'static str {
        match self {
            Commands::Query(_) => "query",
            Commands::Config(_) => "config",
            Commands::Attachment(_) => "attachment",
            Commands::AttachmentAdd(_) => "attachment-add",
            Commands::Init(_) => "init",
            Commands::Conversation(_) => "conversation",
            Commands::Plugin(_) => "plugin",
            Commands::Provider(_) => "provider",
            Commands::Workspace(_) => "workspace",
            Commands::Doctor(_) => "doctor",
            Commands::External(args) => {
                // Use first arg as the command name (it's the subcommand name).
                // Clap puts the subcommand name as the first element.
                if let Some(name) = args.first() {
                    // Leak is fine: this is called once per CLI invocation.
                    return Box::leak(format!("plugin:{name}").into_boxed_str());
                }
                "external"
            }
        }
    }
}

impl IntoPartialAppConfig for Commands {
    fn apply_cli_config(
        &self,
        workspace: Option<&Workspace>,
        partial: PartialAppConfig,
        merged_config: Option<&PartialAppConfig>,
    ) -> Result<PartialAppConfig, Box<dyn std::error::Error + Send + Sync>> {
        match self {
            Commands::Query(args) => args.apply_cli_config(workspace, partial, merged_config),
            Commands::Conversation(args) => {
                args.apply_cli_config(workspace, partial, merged_config)
            }
            Commands::Attachment(_)
            | Commands::AttachmentAdd(_)
            | Commands::Config(_)
            | Commands::Init(_)
            | Commands::Plugin(_)
            | Commands::Provider(_)
            | Commands::Workspace(_)
            | Commands::Doctor(_)
            | Commands::External(_) => Ok(partial),
        }
    }
}

pub(crate) type Output = std::result::Result<(), Error>;

/// Fold a drained persist failure into a command's result.
///
/// With no failure the result passes through.
/// A failure on an otherwise successful run becomes the error, so an unsaved
/// conversation cannot exit zero.
/// Alongside an existing error the failure is attached as metadata: the two can
/// be independent (a provider error and a full disk), and the primary error is
/// the more specific diagnostic.
/// That error stops counting as an expected outcome, because a run that could
/// not save is broken however it was going to exit.
pub(crate) fn fold_persist_failure(result: Output, persist: Option<jp_workspace::Error>) -> Output {
    match (result, persist) {
        (result, None) => result,
        (Ok(()), Some(persist)) => Err(Error::from(crate::error::Error::Workspace(persist))),
        (Err(mut error), Some(persist)) => {
            error.push_metadata("persist_failure", persist.to_string());
            error.expected = false;
            Err(error)
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) struct Error {
    /// The error code.
    ///
    /// Used to exit the CLI with a specific exit code.
    /// This is usually `1`.
    pub(super) code: NonZeroU8,

    /// The optional error message to be displayed to the user.
    pub(super) message: Option<String>,

    /// Metadata to be displayed to the user.
    ///
    /// This is hidden from the user in TTY mode, unless the `--verbose` flag is
    /// set.
    pub(super) metadata: Vec<(String, Value)>,

    /// Whether to disable persistence when this error is encountered.
    pub(super) disable_persistence: bool,

    /// Whether the non-zero status reports an expected outcome instead of a
    /// failure.
    ///
    /// `jp conversation grep` exits 1 when it finds nothing: the status is
    /// non-zero, but the run did what was asked.
    /// Diagnostics that only make sense for a broken run stay quiet for these.
    pub(super) expected: bool,
}

impl Error {
    /// Error for a run stopped by a graceful shutdown request: an unhandled or
    /// escalated Ctrl-C, or SIGTERM.
    ///
    /// Exits with code 130 (128 + SIGINT).
    /// Persistence stays enabled so state mutated before the interrupt survives
    /// the shutdown.
    pub(crate) fn interrupted() -> Self {
        Self {
            code: NonZeroU8::new(130).expect("non-zero"),
            message: Some("Interrupted".to_owned()),
            metadata: vec![],
            disable_persistence: false,
            expected: false,
        }
    }

    pub(super) fn with_persistence(self, persist: bool) -> Self {
        Self {
            disable_persistence: !persist,
            ..self
        }
    }

    /// Mark this error as reporting an expected outcome instead of a failure.
    ///
    /// The exit status stays non-zero; what changes is that the run doesn't
    /// count as broken, so failure-only diagnostics (the trace log location)
    /// stay quiet.
    pub(crate) fn expected(mut self) -> Self {
        self.expected = true;
        self
    }

    /// Append a metadata entry, rendered under the error's message.
    ///
    /// Used to attach a secondary fact to an error that already has a more
    /// specific message of its own.
    pub(super) fn push_metadata(&mut self, key: &str, value: impl Into<Value>) {
        self.metadata.push((key.to_owned(), value.into()));
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "error {}: {} ({})",
            self.code,
            self.message.as_deref().unwrap_or_default(),
            self.metadata
                .iter()
                .map(|(k, v)| format!("{k}:{v}"))
                .collect::<Vec<_>>()
                .join(", "),
        )
    }
}

impl From<u8> for Error {
    fn from(code: u8) -> Self {
        Self {
            code: code.try_into().unwrap_or(NonZeroU8::new(1).unwrap()),
            message: None,
            metadata: vec![],
            disable_persistence: true,
            expected: false,
        }
    }
}

impl From<Box<dyn std::error::Error>> for Error {
    fn from(error: Box<dyn std::error::Error>) -> Self {
        Self::from(error.to_string())
    }
}

impl From<Box<dyn std::error::Error + Send + Sync>> for Error {
    fn from(error: Box<dyn std::error::Error + Send + Sync>) -> Self {
        Self::from(error.to_string())
    }
}

impl From<String> for Error {
    fn from(error: String) -> Self {
        (1, error).into()
    }
}

impl From<&str> for Error {
    fn from(error: &str) -> Self {
        error.to_owned().into()
    }
}

impl From<(u8, String)> for Error {
    fn from((code, message): (u8, String)) -> Self {
        (code, message, vec![]).into()
    }
}

impl From<(u8, &str)> for Error {
    fn from((code, message): (u8, &str)) -> Self {
        (code, message.to_owned()).into()
    }
}

impl From<(u8, String, Vec<(String, Value)>)> for Error {
    fn from((code, message, metadata): (u8, String, Vec<(String, Value)>)) -> Self {
        Self {
            code: code.try_into().unwrap_or(NonZeroU8::new(1).unwrap()),
            message: Some(message),
            metadata: metadata.into_iter().collect(),
            disable_persistence: true,
            expected: false,
        }
    }
}

impl From<(u8, &str, Vec<(String, Value)>)> for Error {
    fn from((code, message, metadata): (u8, &str, Vec<(String, Value)>)) -> Self {
        (code, message.to_string(), metadata).into()
    }
}

impl From<Vec<(String, Value)>> for Error {
    fn from(metadata: Vec<(String, Value)>) -> Self {
        (1, metadata).into()
    }
}

impl From<Vec<(&str, Value)>> for Error {
    fn from(metadata: Vec<(&str, Value)>) -> Self {
        metadata
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect::<Vec<_>>()
            .into()
    }
}

impl From<Vec<(&'static str, String)>> for Error {
    fn from(metadata: Vec<(&'static str, String)>) -> Self {
        metadata
            .into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect::<Vec<_>>()
            .into()
    }
}

impl From<(u8, Vec<(String, Value)>)> for Error {
    fn from((code, mut metadata): (u8, Vec<(String, Value)>)) -> Self {
        let message = metadata
            .iter()
            .position(|(k, _)| k == "message")
            .and_then(|i| metadata.remove(i).1.as_str().map(ToString::to_string))
            .unwrap_or_else(|| "Application error".to_owned());

        (code, message, metadata).into()
    }
}

impl From<MissingModelError> for Error {
    fn from(error: MissingModelError) -> Self {
        crate::error::Error::from(error).into()
    }
}

impl From<crate::error::Error> for Error {
    #[expect(clippy::too_many_lines)]
    fn from(error: crate::error::Error) -> Self {
        use crate::error::Error::*;

        let metadata: Vec<(&str, String)> = match error {
            Command(error) => return error,
            Config(error) => return error.into(),
            Credentials(error) => with_cause(&error, "Credential store error"),
            KeyValue(error) => return error.into(),
            Workspace(error) => return error.into(),
            Conversation(error) => return error.into(),
            Mcp(error) => return error.into(),
            McpEndpoint(error) => [("message", error.to_string())].into(),
            McpHost(error) => with_cause(&error, "MCP Host control failed"),
            McpConnectionLost => [
                (
                    "message",
                    "Lost the connection to the JP MCP Server, so the turn ended".to_owned(),
                ),
                (
                    "suggestion",
                    "The tool calls it could not complete are recorded in the conversation. \
                     Continue the conversation to retry them on a new connection."
                        .to_owned(),
                ),
            ]
            .into(),
            Llm(error) => return error.into(),
            Io(error) => return error.into(),
            Url(error) => return error.into(),
            SyntaxHighlight(error) => return error.into(),
            Template(error) => return error.into(),
            Json(error) => return error.into(),
            Toml(error) => return error.into(),
            Which(error) => return error.into(),
            ConfigLoader(error) => return error.into(),
            Tool(error) => return error.into(),
            ModelId(error) => return error.into(),
            Inquire(error) => return error.into(),
            Fmt(error) => return error.into(),
            NotFound(target, id) => [
                ("message", "Not found".into()),
                ("target", target.into()),
                ("id", id),
            ]
            .into(),
            ArgFile { path, source } => [
                ("message", "Cannot read argument file".into()),
                ("path", path),
                ("error", source.to_string()),
            ]
            .into(),
            Attachment(error) => [
                ("message", "Attachment error".into()),
                ("error", error.clone()),
            ]
            .into(),
            AttachmentFailed { uri, source } => {
                let mut meta = with_cause(source.as_ref(), "Attachment error");
                meta.insert(1, ("uri", uri.to_string()));
                meta
            }
            AttachmentConversationMissing { id, uri } => [
                ("message", "Attachment conversation not found".into()),
                ("id", id.to_string()),
                ("uri", uri.to_string()),
            ]
            .into(),
            InquiryModelOverride { model, source } => {
                let mut meta = with_cause(source.as_ref(), "Inquiry model override is unusable");
                meta.insert(1, ("model", model));
                meta.push((
                    "suggestion",
                    "Fix the provider credentials, or remove \
                     `conversation.inquiry.assistant.model` to run inquiries on the main \
                     assistant model."
                        .to_owned(),
                ));
                meta
            }
            InquiryQuestionModelOverride {
                tool,
                question,
                model,
                source,
            } => {
                let mut meta = with_cause(
                    source.as_ref(),
                    "Inquiry model override for a tool question is unusable",
                );
                meta.insert(1, ("model", model));
                meta.insert(2, ("tool", tool.clone()));
                meta.insert(3, ("question", question.clone()));
                meta.push((
                    "suggestion",
                    format!(
                        "Fix the provider credentials, or remove the model override for question \
                         '{question}' of tool '{tool}' (under \
                         `conversation.tools.{tool}.questions.{question}`) to run this inquiry on \
                         the default inquiry model."
                    ),
                ));
                meta
            }
            Editor(error) => [("message", "Editor error".into()), ("error", error.clone())].into(),
            Task(error) => with_cause(error.as_ref(), "Task error"),
            TemplateUndefinedVariable(var) => [
                ("message", "Undefined template variable".to_owned()),
                ("variable", var),
            ]
            .into(),
            MissingEditor => [("message", "Missing editor".to_owned())].into(),
            NonInteractiveEditor { suggestion } => [
                (
                    "message",
                    "Cannot open the editor: nobody is present to close it".to_owned(),
                ),
                ("suggestion", suggestion.to_owned()),
            ]
            .into(),
            Schema(error) => [("message", "Invalid schema".to_owned()), ("error", error)].into(),
            StructuredData(error) => [
                ("message", "No structured output".to_owned()),
                ("error", error.to_string()),
            ]
            .into(),
            LockTimeout(id) => [
                (
                    "message",
                    format!("Timed out waiting for lock on conversation {id}"),
                ),
                (
                    "suggestion",
                    "Use --no-persist to skip locking, or set $JP_LOCK_DURATION to increase the \
                     timeout."
                        .to_owned(),
                ),
            ]
            .into(),
            TargetHelp { session, multi } => {
                return Self {
                    code: NonZeroU8::new(1).expect("non-zero"),
                    message: Some(format_target_help(session, multi, true)),
                    metadata: vec![],
                    disable_persistence: false,
                    expected: false,
                };
            }
            NoConversationSelected => {
                return Self {
                    code: NonZeroU8::new(1).expect("non-zero"),
                    message: Some("No conversation selected.".to_owned()),
                    metadata: vec![],
                    disable_persistence: false,
                    // Declining the picker is a choice, not a broken run, so
                    // failure-only diagnostics stay quiet.
                    expected: true,
                };
            }
            NoConversationTarget {
                session,
                multi,
                allow_new,
            } => {
                let help = format_target_help(session, multi, true);
                let hint = if allow_new {
                    "Name a conversation with an ID or a keyword, or use --new to start a fresh \
                     one."
                } else {
                    "Name a conversation with an ID or a keyword."
                };
                return Self {
                    code: NonZeroU8::new(1).expect("non-zero"),
                    message: Some(format!("No conversation targeted.\n\n{hint}\n\n{help}")),
                    metadata: vec![],
                    disable_persistence: false,
                    expected: false,
                };
            }
            NewConflictsWithTarget => [(
                "message",
                "Cannot start a new conversation together with --fork, --replay, or --id"
                    .to_owned(),
            )]
            .into(),
            Compaction(error) => [("message", "Compaction error".into()), ("error", error)].into(),
            // One line, no suggestion: the neighbouring variants' `suggestion`
            // field renders as an extra row under the message, which is more
            // than this is worth saying.
            NothingToCompact { id, turns } => [(
                "message",
                format!(
                    "No turns to compact in conversation {id}, the selection resolves to 0 of its \
                     {turns} turns."
                ),
            )]
            .into(),
            SummaryOverlap {
                authored,
                from,
                to,
                required_from,
                required_to,
            } => [
                ("message", "Summary overlap".to_owned()),
                (
                    "reason",
                    if authored {
                        format!(
                            "A summary cannot be nested inside or split across another one, so \
                             your text for turns {from}..{to} would have to stand in for turns \
                             {required_from}..{required_to} as well."
                        )
                    } else {
                        format!(
                            "Summarizing turns {from}..{to} would have to grow to turns \
                             {required_from}..{required_to}, replacing a summary you wrote by \
                             hand with a generated one."
                        )
                    },
                ),
                (
                    "suggestion",
                    format!(
                        "Re-run with `--from {required_from} --to {required_to}` to cover the \
                         whole range, or `jp conversation compact --reset` to drop the existing \
                         compactions first."
                    ),
                ),
            ]
            .into(),
            Label(error) => [("message", "Label error".into()), ("error", error)].into(),
            Summarize { model, reason } => [
                ("message", "Summarization failed".to_owned()),
                ("model", model),
                ("reason", reason),
                (
                    "suggestion",
                    "Retry with a different summarizer model, e.g. `jp conversation compact \
                     --model <model>`, or raise `max_tokens` for the current one."
                        .to_owned(),
                ),
            ]
            .into(),
            TitleGeneration { model, reason } => [
                ("message", "Title generation failed".to_owned()),
                ("model", model),
                ("reason", reason),
                (
                    "suggestion",
                    "Retry with a different model, e.g. `jp conversation title --model <model>`, \
                     or set the title directly with `jp conversation edit --title \"...\"`."
                        .to_owned(),
                ),
            ]
            .into(),
            CliConfig(error) => {
                [("message", "CLI Config error".to_owned()), ("error", error)].into()
            }
            MissingModel(_) => [
                ("message", "No model configured".to_owned()),
                (
                    "suggestion",
                    "Set `assistant.model.id` in a config file, e.g. `jp config set --user-global \
                     assistant.model.id=anthropic/claude-sonnet-5`, or pass `--model`."
                        .to_owned(),
                ),
            ]
            .into(),
            UnknownModel { model, available } => [
                ("message", "Unknown model".into()),
                ("model", model),
                ("available", available.join(", ")),
            ]
            .into(),
            MissingConfigFile { path, searched } => {
                let mut meta = vec![
                    ("message", "Missing config file".into()),
                    ("path", path.to_string()),
                ];
                if !searched.is_empty() {
                    let dirs = searched
                        .iter()
                        .map(|p| format!("  - {p}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    meta.push(("searched", format!("Searched in:\n{dirs}")));
                }
                meta
            }
        };

        Self::from(metadata)
    }
}

fn with_cause(
    mut error: &dyn std::error::Error,
    message: impl Into<String>,
) -> Vec<(&'static str, String)> {
    let mut causes = vec![("message", message.into()), ("", format!("{error:#}"))];
    while let Some(cause) = error.source() {
        error = cause;
        causes.push(("", format!("{error:#}")));
    }

    causes.into_iter().collect()
}

macro_rules! impl_from_error {
    ($error:ty, $message:expr) => {
        impl From<$error> for Error {
            fn from(error: $error) -> Self {
                with_cause(&error, $message).into()
            }
        }
    };
}

impl_from_error!(syntect::Error, "Error while formatting code");
impl_from_error!(
    jp_config::assignment::KvAssignmentError,
    "Key-value assignment error"
);
impl_from_error!(jp_config::Error, "Config error");
impl_from_error!(jp_storage::LoadError, "Storage load error");
impl_from_error!(jp_config::ConfigError, "Config error");
impl_from_error!(jp_config::fs::ConfigLoaderError, "Config loader error");
impl_from_error!(jp_conversation::Error, "Conversation error");
impl_from_error!(jp_tool::Error, "Tool error");
impl_from_error!(jp_mcp::Error, "MCP error");
impl_from_error!(minijinja::Error, "Template error");
impl_from_error!(quick_xml::SeError, "XML serialization error");
impl_from_error!(reqwest::Error, "Error while making HTTP request");
impl_from_error!(serde::de::value::Error, "Deserialization error");
impl_from_error!(serde_json::Error, "Error while parsing JSON");
impl_from_error!(std::io::Error, "IO error");
impl_from_error!(std::num::ParseIntError, "Error parsing integer value");
impl_from_error!(std::str::ParseBoolError, "Error parsing boolean value");
impl_from_error!(toml::de::Error, "Error while parsing TOML");
impl_from_error!(toml::ser::Error, "Error while serializing TOML");
impl_from_error!(url::ParseError, "Error while parsing URL");
impl_from_error!(which::Error, "Which error");
impl_from_error!(jp_config::model::id::ModelIdConfigError, "Model ID error");
impl_from_error!(jp_config::model::id::ModelIdError, "Model ID error");
impl_from_error!(inquire::error::InquireError, "Inquire error");
impl_from_error!(tokio::task::JoinError, "Join error");
impl_from_error!(std::fmt::Error, "fmt error");

impl From<jp_llm::Error> for Error {
    fn from(error: jp_llm::Error) -> Self {
        use jp_llm::Error::*;

        let metadata: Vec<(&str, String)> = match error {
            OpenRouter(error) => return error.into(),
            Conversation(error) => return error.into(),
            XmlSerialization(error) => return error.into(),
            Config(error) => return error.into(),
            Json(error) => return error.into(),
            Request(error) => return error.into(),
            Url(error) => return error.into(),
            ModelIdConfig(error) => return error.into(),
            ModelId(error) => return error.into(),
            MissingEnv(variable) => [
                ("message", "Missing environment variable".into()),
                ("variable", variable),
            ]
            .into(),
            CredentialChain(error) => with_cause(&error, "No usable credential"),
            OpenaiCredentialChain(error) => with_cause(&error, "No usable credential"),
            ApiKeyChain(error) => with_cause(&error, "No usable credential"),
            UnsupportedForCredential(error) => [
                ("message", "Unsupported for the resolved credential".into()),
                ("error", error),
            ]
            .into(),
            InvalidResponse(error) => [
                ("message", "Invalid response received".into()),
                ("error", error),
            ]
            .into(),
            OpenaiClient(error) => with_cause(&error, "OpenAI client error"),
            OpenaiEvent(error) => with_cause(&error, "OpenAI stream error"),
            OpenaiResponse(error) => [
                ("message", "OpenAI response error".into()),
                ("error", error.message),
                ("code", error.code.unwrap_or_default()),
                ("type", error.r#type),
                ("param", error.param.unwrap_or_default()),
            ]
            .into(),
            OpenaiStatusCode {
                status_code,
                response,
            } => [
                ("message", "OpenAI status code error".into()),
                ("status_code", status_code.as_u16().to_string()),
                ("response", response),
            ]
            .into(),
            AnthropicAcp(error) => with_cause(&error, "Anthropic ACP subscription error"),
            Anthropic(anthropic_error) => [
                ("message", "Anthropic error".into()),
                ("error", anthropic_error.to_string()),
            ]
            .into(),
            AnthropicRequestBuilder(error) => [
                ("message", "Anthropic request builder error".into()),
                ("error", error.to_string()),
            ]
            .into(),
            Ollama(error) => [
                ("message", "Ollama error".into()),
                ("error", error.to_string()),
            ]
            .into(),
            Gemini(error) => [
                ("message", "Gemini error".into()),
                ("error", error.to_string()),
            ]
            .into(),
            RateLimit { retry_after } => [
                ("message", "Rate limited".into()),
                (
                    "retry_after",
                    retry_after.unwrap_or_default().as_secs().to_string(),
                ),
            ]
            .into(),
            UnknownModel(model) => [("message", "Unknown model".into()), ("model", model)].into(),
            UnsupportedServiceTier { provider, tier } => [
                ("message", "Unsupported service tier".into()),
                ("provider", provider.to_string()),
                ("tier", tier.to_string()),
            ]
            .into(),
            error @ UnsupportedOutputSchema { .. } => [
                ("message", "Unsupported structured output schema".into()),
                ("error", error.to_string()),
            ]
            .into(),
            Stream(stream_error) => [
                ("message", "Stream error".into()),
                ("error", stream_error.to_string()),
                ("kind", format!("{:?}", stream_error.kind)),
            ]
            .into(),
        };

        Self::from(metadata)
    }
}

impl From<jp_openrouter::Error> for Error {
    fn from(error: jp_openrouter::Error) -> Self {
        use jp_openrouter::Error::*;

        let metadata: Vec<(&str, Value)> = match error {
            Request(error) => return error.into(),
            Json(error) => return error.into(),
            Io(error) => return error.into(),
            Stream(string) => [
                ("message", "Error while processing stream".into()),
                ("error", string.into()),
            ]
            .into(),
            Api { code, message } => [
                ("message", "LLM Provider API error".into()),
                ("code", code.into()),
                ("message", message.into()),
            ]
            .into(),
            Config(message) => [
                ("message", "Config error".into()),
                ("error", message.into()),
            ]
            .into(),
        };

        Self::from(metadata)
    }
}

impl From<jp_workspace::Error> for Error {
    fn from(error: jp_workspace::Error) -> Self {
        use jp_workspace::Error::*;

        let metadata: Vec<(&str, Value)> = match error {
            Conversation(error) => return error.into(),
            Storage(error) => return error.into(),
            Load(error) => return error.into(),
            Io(error) => return error.into(),
            Config(error) => return error.into(),
            NotDir(path) => [
                ("message", "Path is not a directory.".into()),
                ("path", path.to_string().into()),
            ]
            .into(),
            MissingStorage => [("message", "Missing storage directory".into())].into(),
            WorkspaceNotFound(path) => [
                ("message", "No workspace found".into()),
                ("path", path.to_string().into()),
            ]
            .into(),
            LockFailed(id) => [(
                "message",
                format!("Failed to lock conversation {id}").into(),
            )]
            .into(),
            MissingHome => [("message", "Missing home directory".into())].into(),
            NotFound(target, id) => [
                ("message", "Not found".into()),
                ("target", target.into()),
                ("id", id.into()),
            ]
            .into(),
            Exists { target, id } => [
                ("message", "Exists".into()),
                ("target", target.into()),
                ("id", id.into()),
            ]
            .into(),
            Id(error) => [
                ("message", "Invalid workspace ID".into()),
                ("error", error.clone().into()),
            ]
            .into(),
        };

        Self::from(metadata)
    }
}

impl From<jp_storage::Error> for Error {
    fn from(error: jp_storage::Error) -> Self {
        use jp_storage::Error;

        let metadata: Vec<(&str, Value)> = match error {
            Error::Conversation(error) => return error.into(),
            Error::Io(error) => return error.into(),
            Error::Json(error) => return error.into(),
            Error::Toml(error) => return error.into(),
            Error::Config(error) => return error.into(),
            Error::NotDir(path) => [
                ("message", "Path is not a directory.".into()),
                ("path", path.to_string().into()),
            ]
            .into(),
            Error::OutOfSpace { path, source } => [
                ("message", "No space left on device".into()),
                ("path", path.to_string().into()),
                ("error", source.to_string().into()),
                (
                    "suggestion",
                    "Free up disk space and re-run. Anything after the last successful write was \
                     not saved."
                        .into(),
                ),
            ]
            .into(),
            Error::WriteFailed { path, source } => [
                ("message", "Failed to write file".into()),
                ("path", path.to_string().into()),
                ("error", source.to_string().into()),
            ]
            .into(),
            Error::ReadFailed { path, source } => [
                ("message", "Failed to read".into()),
                ("path", path.to_string().into()),
                ("error", source.to_string().into()),
            ]
            .into(),
            Error::RenameFailed { from, to, source } => [
                ("message", "Failed to move file into place".into()),
                ("from", from.to_string().into()),
                ("to", to.to_string().into()),
                ("error", source.to_string().into()),
            ]
            .into(),
            Error::ConversationNotFound(id) => [
                ("message", "Conversation not found.".into()),
                ("id", id.to_string().into()),
            ]
            .into(),
            Error::ConversationExists { id, from, existing } => {
                conversation_exists(id, &from, &existing)
            }
        };

        Self::from(metadata)
    }
}

/// Format the CLI error metadata for [`jp_storage::Error::ConversationExists`].
fn conversation_exists(
    id: ConversationId,
    from: &Utf8Path,
    existing: &Utf8Path,
) -> Vec<(&'static str, Value)> {
    let subject = format!("Conversation {id}").bold().yellow();

    vec![
        (
            "message",
            format!("{subject} already exists at destination").into(),
        ),
        ("from", from.to_string().into()),
        ("existing", existing.to_string().into()),
    ]
}

impl From<jp_id::Error> for Error {
    fn from(error: jp_id::Error) -> Self {
        use jp_id::Error::*;

        let metadata: Vec<(&str, Value)> = match error {
            MissingPrefix(prefix) => [
                ("message", "Missing prefix".into()),
                ("prefix", prefix.into()),
            ]
            .into(),
            InvalidPrefix(expected, actual) => [
                ("message", "Invalid prefix".into()),
                ("expected", expected.into()),
                ("actual", actual.into()),
            ]
            .into(),
            MissingVariant => [("message", "Missing variant".into())].into(),
            InvalidVariant(variant) => [
                ("message", "Invalid variant".into()),
                ("variant", variant.to_string().into()),
            ]
            .into(),
            UnexpectedVariant(expected, variant) => [
                ("message", "Unexpected variant".into()),
                ("variant", variant.to_string().into()),
                ("expected", expected.to_string().into()),
            ]
            .into(),
            MissingTargetId => [("message", "Missing target ID".into())].into(),
            InvalidTimestamp(timestamp) => [
                ("message", "Invalid timestamp".into()),
                ("timestamp", timestamp.into()),
            ]
            .into(),
            MissingGlobalId => [("message", "Missing global ID".into())].into(),
            InvalidGlobalId(id) => [
                ("message", "Invalid workspace ID".into()),
                ("id", id.into()),
            ]
            .into(),
        };

        Self::from(metadata)
    }
}

#[cfg(test)]
#[path = "cmd_tests.rs"]
mod tests;
