//! Qualified Claude SDK options assembled from a resolved JP request.

use std::collections::BTreeMap;

use async_anthropic::types::{Effort, ExtendedThinking, JsonOutputFormat, ThinkingDisplay};
use jp_config::assistant::request::CachePolicy;
use serde::Serialize;
use serde_json::Value;

use super::{
    subscription_model,
    transcript::{PreparedRequest, SESSION_TITLE},
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Extension<'a> {
    claude_code: ClaudeCode<'a>,
}

#[derive(Serialize)]
struct ClaudeCode<'a> {
    #[serde(rename = "emitRawSDKMessages")]
    emit_raw_sdk_messages: bool,
    options: Options<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Options<'a> {
    system_prompt: CustomPrompt<'a>,
    model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<&'a Effort>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<Thinking>,
    tools: [(); 0],
    allowed_tools: [(); 0],
    strict_mcp_config: bool,
    setting_sources: [(); 0],
    settings: Settings,
    persist_session: bool,
    env: &'a BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_format: Option<&'a JsonOutputFormat>,
    /// Session title for `session/new` requests.
    /// Resumed sessions read the title from their transcript instead.
    title: &'static str,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum CustomPrompt<'a> {
    Custom { prompt: &'a str, snapshot: bool },
}

/// Claude Code's `ThinkingConfig`.
///
/// Structurally identical to [`ExtendedThinking`] apart from `budgetTokens`,
/// which the SDK spells in camelCase where the Anthropic API uses
/// `budget_tokens`.
/// That single difference is the only reason this type exists.
///
/// `display` carries more weight than its size suggests.
/// Opus 4.7 and later default it to `omitted`, which leaves the model reasoning
/// and billing for tokens that arrive as empty thinking blocks.
#[derive(Serialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum Thinking {
    Enabled {
        budget_tokens: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        display: Option<ThinkingDisplay>,
    },
    Adaptive {
        #[serde(skip_serializing_if = "Option::is_none")]
        display: Option<ThinkingDisplay>,
    },
    Disabled,
    BetweenTools,
}

impl From<&ExtendedThinking> for Thinking {
    // Every variant is destructured field by field, with no `..` rest pattern:
    // a field added to `ExtendedThinking` has to fail the build here instead of
    // being dropped silently on the way to Claude Code.
    fn from(thinking: &ExtendedThinking) -> Self {
        match thinking {
            ExtendedThinking::Enabled {
                budget_tokens,
                display,
            } => Self::Enabled {
                budget_tokens: *budget_tokens,
                display: display.clone(),
            },
            // Claude Code builds the Anthropic request on this route, so a
            // `block_binding` has no request to travel in.
            ExtendedThinking::Adaptive {
                display,
                block_binding: _,
            } => Self::Adaptive {
                display: display.clone(),
            },
            ExtendedThinking::Disabled => Self::Disabled,
            ExtendedThinking::BetweenTools => Self::BetweenTools,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    disable_all_hooks: bool,
    auto_memory_enabled: bool,
    switch_models_on_flag: bool,
    permissions: Permissions,
}

#[derive(Serialize)]
struct Permissions {
    ask: [&'static str; 1],
}

pub(super) fn metadata(
    prepared: &PreparedRequest,
    env: &BTreeMap<String, String>,
) -> Result<Value, serde_json::Error> {
    let thinking = prepared.thinking.as_ref().map(Thinking::from);
    serde_json::to_value(Extension {
        claude_code: ClaudeCode {
            emit_raw_sdk_messages: true,
            options: Options {
                system_prompt: CustomPrompt::Custom {
                    prompt: &prepared.system_prompt,
                    snapshot: false,
                },
                // Session metadata is sent before the adapter returns its
                // offered model list, so pass the API model name here; once the
                // session opens, `drive` resolves the `model` config option
                // against the offered list.
                model: subscription_model(&prepared.model, &[]),
                effort: prepared.effort.as_ref(),
                thinking,
                tools: [],
                allowed_tools: [],
                strict_mcp_config: true,
                setting_sources: [],
                settings: Settings {
                    disable_all_hooks: true,
                    auto_memory_enabled: false,
                    // End safety-flagged requests as refusals (matching the
                    // HTTP route) rather than switching to a fallback model.
                    switch_models_on_flag: false,
                    // Even unattended JP tools need the adapter callback for
                    // correlation; the JP MCP Host decides whether to prompt.
                    permissions: Permissions {
                        ask: ["mcp__jp__*"],
                    },
                },
                persist_session: !prepared.history.is_empty(),
                env,
                output_format: prepared.schema.as_ref(),
                title: SESSION_TITLE,
            },
        },
    })
}

/// The adapter's wall-clock timeout for one tool call, in milliseconds.
///
/// `MCP_TOOL_TIMEOUT` cannot be disabled, so set it to the maximum 32-bit
/// millisecond value (~24 days) so no user prompt exceeds it.
const NO_TIMEOUT: i32 = i32::MAX;

/// Environment variables controlling what Claude Code adds to the model's
/// context.
const CONTEXT_SWITCHES: &[(&str, &str)] = &[
    // Disable Claude Code's built-in commit and PR workflow instructions and
    // git status snapshot.
    ("CLAUDE_CODE_DISABLE_GIT_INSTRUCTIONS", "1"),
    // Without this, Claude Code expands `@path` mentions into file contents,
    // bypassing JP's tool access policy and writing records that JP's
    // transcript does not reproduce (breaking the next turn's cache).
    // Disabling attachments sends the prompt as written while keeping the
    // session's context records.
    ("CLAUDE_CODE_DISABLE_ATTACHMENTS", "1"),
    // Without this, Claude Code sends a session's environment, model, and date
    // context as a mid-conversation system message. When a turn makes a single
    // request, its last cache breakpoint lands on that message, and the API
    // does not reuse that cache entry on the next turn
    // (anthropics/anthropic-sdk-python#2080). With the capability off, the
    // context goes into the first prompt's user message as `<system-reminder>`
    // blocks, and the breakpoint lands on the prompt.
    // The variable is undocumented; the recorded cross-turn test fails if a
    // Claude Code release stops honoring it.
    ("CLAUDE_CODE_MODEL_CAPABILITIES", "-mid_conv_system"),
    // Without this, Claude Code appends "The user hasn't heard from you in a
    // while..." after the tool results of consecutive tool calls with no
    // visible text. JP's transcript omits that reminder, so on the next turn
    // every thinking block written after the reminder is replayed against a
    // changed prefix. The variable is undocumented
    // (anthropics/claude-code#112908) and has no automated test, so verify it
    // manually when updating the runtime (W-00dxybe#context-switches).
    ("CLAUDE_CODE_SILENT_TURN_REMINDER", "0"),
];

pub(super) fn environment(
    prepared: &PreparedRequest,
    cache: CachePolicy,
) -> BTreeMap<String, String> {
    let mut environment = BTreeMap::from([
        ("CLAUDE_CODE_DISABLE_AUTO_MEMORY".into(), "1".into()),
        ("DISABLE_AUTO_COMPACT".into(), "1".into()),
        ("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS".into(), "1".into()),
        ("CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS".into(), "0".into()),
        ("ENABLE_TOOL_SEARCH".into(), "false".into()),
        ("MAX_MCP_OUTPUT_TOKENS".into(), "100000".into()),
        // Prevent Claude Code from sending usage telemetry and error logs to
        // third-party hosts during a JP request.
        ("DISABLE_TELEMETRY".into(), "1".into()),
        (
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(),
            "1".into(),
        ),
        // A JP tool call stays silent while its approval prompt is open, and
        // the adapter's two per-call timers measure wall-clock time whether or
        // not JP is running: a closed laptop looks the same as a hung server.
        // Both timers would otherwise abort the call while the prompt is still
        // waiting for the user.
        //
        // Disable the idle check rather than sending progress notifications,
        // because a suspended process cannot send heartbeats to reset the timer.
        //
        // JP owns tool-call cancellation: the interrupt handler cancels a call
        // the user abandons, and the MCP Host holds the HTTP response open
        // until then.
        ("CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT".into(), "0".into()),
        ("MCP_TOOL_TIMEOUT".into(), NO_TIMEOUT.to_string()),
    ]);
    environment.extend(
        CONTEXT_SWITCHES
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
    );
    if let Some(max_tokens) = prepared.max_tokens {
        environment.insert(
            "CLAUDE_CODE_MAX_OUTPUT_TOKENS".into(),
            max_tokens.to_string(),
        );
    }
    if cache == CachePolicy::Off {
        environment.insert("DISABLE_PROMPT_CACHING".into(), "1".into());
    }
    environment
}

#[cfg(test)]
#[path = "options_tests.rs"]
mod tests;
