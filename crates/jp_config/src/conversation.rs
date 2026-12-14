//! Conversation-specific configuration for Jean-Pierre.

pub mod attachment;
pub mod compaction;
pub mod label;
pub mod title;
pub mod tool;
pub mod turn_summary;

use schematic::{Config, ConfigEnum, ConfigError, HandlerError};

use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, UnknownKeys, missing_key},
    assistant::{AssistantConfig, PartialAssistantConfig},
    conversation::{
        attachment::{AttachmentConfig, PartialAttachmentConfig},
        compaction::{CompactionConfig, PartialCompactionConfig},
        label::LabelConfig,
        title::{PartialTitleConfig, TitleConfig},
        tool::{PartialToolsConfig, ToolsConfig},
        turn_summary::{PartialTurnSummaryConfig, TurnSummaryConfig},
    },
    delta::{
        PartialConfigDelta, delta_mergeable_map, delta_mergeable_map_at, delta_mergeable_vec,
        delta_opt, delta_opt_at, path,
    },
    fill::{FillDefaults, fill_map},
    internal::merge::{map_with_strategy, vec_with_strategy},
    partial::{ToPartial, partial_opt},
    types::{
        map::{MergeableMap, map_to_partial_per_key},
        vec::{MergeableVec, MergedVec, vec_to_mergeable_partial},
    },
    validate::Validator,
};

/// Conversation-specific configuration.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct ConversationConfig {
    /// Title configuration.
    ///
    /// This section configures how conversation titles are generated.
    #[setting(nested)]
    pub title: TitleConfig,

    /// Turn summary configuration.
    ///
    /// This section configures how turn summaries are generated: one-line
    /// descriptions of what each turn asked and accomplished.
    #[setting(nested)]
    pub turn_summary: TurnSummaryConfig,

    /// Tool configuration.
    ///
    /// This section configures tool usage within conversations.
    #[setting(nested)]
    pub tools: ToolsConfig,

    /// Compaction configuration.
    ///
    /// Controls how conversation compaction works, including rules for
    /// stripping reasoning, tool calls, and summarization.
    #[setting(nested)]
    pub compaction: CompactionConfig,

    /// Content attached to the conversation, such as files, web pages, or the
    /// output of a command.
    ///
    /// Defaults to no attachments.
    ///
    /// Each attachment is read once, by the first query after it is listed
    /// here, and its content is stored with that query's message.
    /// Later queries send the stored content, so a file that changes afterwards
    /// is not read again.
    /// To read an attachment again, pass it to `jp query --attach`, which
    /// stores its current content with the new message.
    /// Removing an entry prevents future queries from reading it, while content
    /// already attached stays in the conversation and is still sent.
    ///
    /// ```toml
    /// [conversation]
    /// attachments = ["file:docs/architecture.md", "cmd://git?arg=status"]
    /// ```
    #[setting(
        nested,
        partial_via = MergeableVec::<AttachmentConfig>,
        default = default_attachments,
        merge = vec_with_strategy,
    )]
    pub attachments: Vec<AttachmentConfig>,

    /// Label rules applied to conversations.
    ///
    /// Each entry declares how one label's value is produced and when it is
    /// applied; the map key is the label key.
    /// See the `conversation.labels` section for the accepted shapes.
    #[setting(nested, merge = map_with_strategy)]
    pub labels: MergeableMap<LabelConfig>,

    /// Inquiry configuration.
    ///
    /// Controls the assistant model and settings used when a tool asks the
    /// assistant a question (via `QuestionTarget::Assistant`).
    #[setting(nested)]
    pub inquiry: InquiryConfig,

    /// Whether new conversations start local-only.
    ///
    /// A local conversation is kept out of the workspace's `.jp/conversations/`
    /// directory, so it is never committed to version control.
    /// Defaults to `false`, where new conversations are projected into the
    /// workspace and can be committed.
    /// Equivalent to passing `--local` to `jp query`.
    #[setting(default)]
    pub start_local: bool,

    /// Default conversation to target when no session mapping exists and no
    /// `--id` flag is provided.
    ///
    /// - `ask`: show an interactive picker or error in non-interactive mode
    /// - `last-activated` / `last`: most recently activated conversation
    /// - `last-created`: most recently created conversation
    /// - `previous` / `prev`: session's previously active conversation
    /// - `jp-c...`: a specific conversation ID
    pub default_id: Option<DefaultConversationId>,
}

impl Validator for ConversationConfig {
    fn validate(&self) -> Result<(), ConfigError> {
        self.tools.validate()?;

        for key in self.labels.keys() {
            label::validate_key(key)
                .map_err(|error| HandlerError::new(format!("conversation.labels: {error}")))?;
        }

        Ok(())
    }
}

impl AssignKeyValue for PartialConversationConfig {
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            _ if kv.p("title") => self.title.assign(kv, unknown)?,
            _ if kv.p("turn_summary") => self.turn_summary.assign(kv, unknown)?,
            _ if kv.p("tools") => self.tools.assign(kv, unknown)?,
            _ if kv.p("compaction") => self.compaction.assign(kv, unknown)?,
            _ if kv.p("attachments") => kv.try_vec_of_nested(self.attachments.as_mut(), unknown)?,
            _ if kv.p("labels") => kv.assign_to_mergeable_entry(&mut self.labels, unknown)?,
            _ if kv.p("inquiry") => self.inquiry.assign(kv, unknown)?,
            _ if kv.p("start_local") => self.start_local = kv.try_some_bool()?,
            "default_id" => self.default_id = kv.try_some_from_str()?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialConversationConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            title: self.title.delta(next.title),
            turn_summary: self.turn_summary.delta(next.turn_summary),
            tools: self.tools.delta(next.tools),
            compaction: self.compaction.delta(next.compaction),
            attachments: delta_mergeable_vec(&self.attachments, next.attachments),
            inquiry: self.inquiry.delta(next.inquiry),
            start_local: delta_opt(self.start_local.as_ref(), next.start_local),
            default_id: delta_opt(self.default_id.as_ref(), next.default_id),
            labels: delta_mergeable_map(&self.labels, next.labels),
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        Self {
            title: self
                .title
                .delta_with_unsets(next.title, &path(prefix, "title"), unsets),
            turn_summary: self.turn_summary.delta_with_unsets(
                next.turn_summary,
                &path(prefix, "turn_summary"),
                unsets,
            ),
            tools: self
                .tools
                .delta_with_unsets(next.tools, &path(prefix, "tools"), unsets),
            compaction: self.compaction.delta(next.compaction),
            attachments: delta_mergeable_vec(&self.attachments, next.attachments),
            inquiry: self
                .inquiry
                .delta_with_unsets(next.inquiry, &path(prefix, "inquiry"), unsets),
            start_local: delta_opt(self.start_local.as_ref(), next.start_local),
            default_id: delta_opt_at(
                &path(prefix, "default_id"),
                self.default_id.as_ref(),
                next.default_id,
                unsets,
            ),
            labels: delta_mergeable_map_at(
                &path(prefix, "labels"),
                &self.labels,
                next.labels,
                unsets,
            ),
        }
    }
}

impl FillDefaults for PartialConversationConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            title: self.title.fill_from(defaults.title),
            turn_summary: self.turn_summary.fill_from(defaults.turn_summary),
            tools: self.tools.fill_from(defaults.tools),
            compaction: self.compaction.fill_from(defaults.compaction),
            attachments: self.attachments.fill_from(defaults.attachments),
            // Key by key, so a rule only the defaults declare is added while
            // one this layer already has keeps its own value. A map that states
            // a strategy is left alone: its owner said how it combines.
            labels: match self.labels {
                merged @ MergeableMap::Merged(_) => merged,
                MergeableMap::Map(entries) => fill_map(entries, defaults.labels.into_map()).into(),
            },
            inquiry: self.inquiry.fill_from(defaults.inquiry),
            start_local: self.start_local.or(defaults.start_local),
            default_id: self.default_id.or(defaults.default_id),
        }
    }
}

impl ToPartial for ConversationConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            title: self.title.to_partial(),
            turn_summary: self.turn_summary.to_partial(),
            tools: self.tools.to_partial(),
            compaction: self.compaction.to_partial(),
            attachments: vec_to_mergeable_partial(&self.attachments),
            // Per key rather than `replace`: a label rule the workspace config
            // gained after this conversation was created still reaches it.
            labels: map_to_partial_per_key(self.labels.iter()),
            inquiry: self.inquiry.to_partial(),
            start_local: partial_opt(&self.start_local, defaults.start_local),
            default_id: self.default_id.clone(),
        }
    }
}

/// Inquiry-specific configuration.
///
/// Controls the model and settings used when a tool routes a question to the
/// assistant instead of the user.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct InquiryConfig {
    /// Assistant settings for inquiry requests.
    ///
    /// Accepts every key from the top-level `assistant` section.
    /// Keys left unset here take the value from `assistant`, so
    /// `conversation.inquiry.assistant.model.id` can point an inquiry at a
    /// cheaper model while its system prompt and request settings stay whatever
    /// the main assistant uses.
    #[setting(nested)]
    pub assistant: AssistantConfig,

    /// Action to take when the inquiry model cannot be reached.
    ///
    /// - `assistant`: Fall back to the main assistant model (default).
    /// - `fail`: Fail the tool call that initiated the inquiry.
    ///
    /// In both cases, the model ID and error are logged as a warning.
    /// Applies when the provider cannot be initialized (for example, a missing
    /// API key), when model details cannot be fetched (an unknown model or
    /// expired login), or when the request fails after retries.
    /// Malformed or invalid responses from the inquiry model are not retried on
    /// the fallback model.
    /// Per-question model overrides also fall back to the main assistant model.
    ///
    /// With `assistant`, the question and its conversation context are sent to
    /// the main assistant's provider.
    /// Set `fail` if inquiries must stay on their configured provider, such as
    /// a local model kept for privacy.
    #[setting(default)]
    pub on_error: InquiryOnError,
}

/// Action to take when the inquiry model cannot be reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ConfigEnum)]
#[config(rename_all = "snake_case", serde_as_string)]
pub enum InquiryOnError {
    /// Fall back to the main assistant model.
    #[default]
    Assistant,

    /// Fail the tool call that initiated the inquiry.
    Fail,
}

impl AssignKeyValue for PartialInquiryConfig {
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            _ if kv.p("assistant") => self.assistant.assign(kv, unknown)?,
            "on_error" => self.on_error = kv.try_some_from_str()?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialInquiryConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            assistant: self.assistant.delta(next.assistant),
            on_error: delta_opt(self.on_error.as_ref(), next.on_error),
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        Self {
            assistant: self.assistant.delta_with_unsets(
                next.assistant,
                &path(prefix, "assistant"),
                unsets,
            ),
            on_error: delta_opt_at(
                &path(prefix, "on_error"),
                self.on_error.as_ref(),
                next.on_error,
                unsets,
            ),
        }
    }
}

impl FillDefaults for PartialInquiryConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            assistant: self.assistant.fill_from(defaults.assistant),
            on_error: self.on_error.or(defaults.on_error),
        }
    }
}

impl ToPartial for InquiryConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            assistant: self.assistant.to_partial(),
            on_error: partial_opt(&self.on_error, defaults.on_error),
        }
    }
}

/// Which conversation to default to when no session mapping exists.
///
/// This is read during conversation resolution, before the full config is
/// built.
/// It cannot be set per-conversation (circular dependency).
#[derive(Debug, Clone, PartialEq, Default, ConfigEnum)]
#[config(serde_as_string)]
pub enum DefaultConversationId {
    /// Show an interactive picker (TTY) or error (non-interactive).
    #[default]
    Ask,

    /// Most recently activated conversation (any session).
    #[variant(aliases("last", "last_activated"))]
    LastActivated,

    /// Most recently created conversation.
    #[variant(aliases("last_created"))]
    LastCreated,

    /// Session's previously active conversation.
    #[variant(aliases("prev"))]
    Previous,

    /// A specific conversation ID.
    #[variant(fallback)]
    Id(String),
}

impl DefaultConversationId {
    /// Returns `true` if this is the default `Ask` variant.
    #[must_use]
    pub const fn is_ask(&self) -> bool {
        matches!(self, Self::Ask)
    }
}

/// Default attachments: empty vec with dedup enabled.
///
/// The `discard_when_merged: true` means the empty vec is thrown away when real
/// attachments arrive, but the `dedup: Some(true)` flag inherits to the
/// replacement (because `next` has `dedup: None` / "inherit").
#[expect(clippy::trivially_copy_pass_by_ref, clippy::unnecessary_wraps)]
const fn default_attachments(
    _: &(),
) -> schematic::TransformResult<MergeableVec<PartialAttachmentConfig>> {
    Ok(MergeableVec::Merged(MergedVec {
        value: vec![],
        strategy: None,
        dedup: Some(true),
        discard_when_merged: true,
    }))
}

#[cfg(test)]
#[path = "conversation_tests.rs"]
mod tests;
