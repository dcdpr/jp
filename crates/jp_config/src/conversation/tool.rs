//! Tool configuration for conversations.

use std::{fmt, iter, str::FromStr};

use indexmap::IndexMap;
use schematic::{Config, ConfigEnum, ConfigError, HandlerError, PartialConfig as _};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crate::types::command::{
    CommandConfig, CommandConfigOrString, PartialCommandConfig, PartialCommandConfigOrString,
};
use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, UnknownKeys, missing_key},
    assistant::PartialAssistantConfig,
    conversation::tool::{
        access::{AccessConfig, PartialAccessConfig},
        size_threshold::SizeThreshold,
        style::{DisplayStyleConfig, PartialDisplayStyleConfig},
    },
    delta::{
        PartialConfigDelta, delta_mergeable_map, delta_mergeable_map_at, delta_mergeable_value_map,
        delta_mergeable_value_map_at, delta_opt, delta_opt_at, delta_opt_partial,
        delta_opt_partial_at, delta_vec, path,
    },
    fill::{FillDefaults, fill_map},
    internal::merge::map_with_strategy,
    partial::{ToPartial, partial_opt, partial_opt_config, partial_opts},
    types::{
        json_value::JsonValue,
        map::{MergeableMap, map_to_partial_per_key},
    },
    validate::Validator,
};

pub mod access;
pub mod size_threshold;
pub mod style;

/// Tools configuration.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct ToolsConfig {
    /// Global config
    ///
    /// This section configures global defaults for all tools.
    #[setting(nested, rename = "*")]
    pub defaults: ToolsDefaultsConfig,

    /// Tool config
    ///
    /// This section configures individual tools.
    /// The key is the tool ID, and cannot contain a comma: a comma separates
    /// one tool ID from the next wherever several are named at once.
    #[setting(nested, flatten, merge = map_with_strategy)]
    tools: MergeableMap<ToolConfig>,
}

impl AssignKeyValue for PartialToolsConfig {
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            // The tools map is flattened, so a wrapper stating how it merges
            // arrives with no key of its own — where an object naming several
            // tools also arrives. Its `value` and `strategy` are the wrapper's
            // keys, not tool names, so it goes to the map rather than being
            // dispatched key by key.
            "" if kv.states_map_strategy() => {
                kv.assign_to_mergeable_entry(&mut self.tools, unknown)?;
            }
            "" => kv.try_merge_object(self, unknown)?,
            _ if kv.p("*") => self.defaults.assign(kv, unknown)?,
            _ => kv.assign_to_mergeable_entry(&mut self.tools, unknown)?,
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialToolsConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            defaults: self.defaults.delta(next.defaults),
            tools: delta_mergeable_map(&self.tools, next.tools),
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        Self {
            defaults: self
                .defaults
                .delta_with_unsets(next.defaults, &path(prefix, "*"), unsets),
            tools: delta_mergeable_map_at(prefix, &self.tools, next.tools, unsets),
        }
    }
}

impl FillDefaults for PartialToolsConfig {
    fn fill_from(self, defaults: Self) -> Self {
        let tool_defaults = self.defaults.fill_from(defaults.defaults);

        // A tool declaring any `style` field of its own resolves to a whole
        // `DisplayStyleConfig`, at which point the fields it didn't set are
        // indistinguishable from the ones it did. Fill the gaps from the `*`
        // block here, while the partial still records what the tool asked for,
        // so a single `[conversation.tools.'*'.style]` key reaches every tool.
        //
        // `access` is deliberately not filled the same way, at either level: a
        // tool's grants must be complete where they are written, so the `*`
        // block applies whole or not at all, `fs` and `env` together (resolved
        // in `ToolConfigWithDefaults::access`).
        let fill_style = |mut tool: PartialToolConfig| {
            tool.style = tool
                .style
                .map(|style| style.fill_from(tool_defaults.style.clone()));
            tool
        };

        let tools = match self.tools {
            // A map that states a strategy said how it combines, so only its
            // tools' styles are filled and no default tool joins them.
            MergeableMap::Merged(mut merged) => {
                merged.value = merged
                    .value
                    .into_iter()
                    .map(|(name, tool)| (name, fill_style(tool)))
                    .collect();

                MergeableMap::Merged(merged)
            }

            // Key by key, so a tool only the defaults declare is added while
            // one this layer already has keeps its own value.
            MergeableMap::Map(entries) => {
                let entries = entries
                    .into_iter()
                    .map(|(name, tool)| (name, fill_style(tool)))
                    .collect();

                fill_map(entries, defaults.tools.into_map()).into()
            }
        };

        Self {
            defaults: tool_defaults,
            tools,
        }
    }
}

impl ToPartial for ToolsConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = self.defaults.to_partial();

        // A per-tool style field that merely equals the `*` value holds no
        // choice of the tool's: `fill_from` put it there. Recording it as a
        // per-tool key would pin it, and a later layer changing `*` could never
        // reach the tool again.
        //
        // Equality is the only signal available here. A resolved `ToolConfig`
        // records values, not whether the user wrote them, so a style field
        // deliberately set to the same value as the `*` block is
        // indistinguishable from an inherited one and is dropped. It then
        // follows a later `*`-only change instead of holding its own value.
        let tools = self
            .tools
            .iter()
            .map(|(name, tool)| {
                let mut tool = tool.to_partial();
                tool.style = tool
                    .style
                    .map(|style| defaults.style.delta(style))
                    .filter(|style| !style.is_empty());

                (name.clone(), tool)
            })
            .collect::<IndexMap<_, _>>()
            .into();

        Self::Partial { defaults, tools }
    }
}

impl ToolsConfig {
    /// Get a tool configuration by name.
    ///
    /// This returns [`ToolConfigWithDefaults`], merging the global defaults
    /// into the tool configuration.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<ToolConfigWithDefaults> {
        self.tools
            .get(name)
            .cloned()
            .map(|tool| ToolConfigWithDefaults {
                tool,
                defaults: self.defaults.clone(),
            })
    }

    /// Returns `true` if a tool with the given name is configured.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.tools.contains_key(name)
    }

    /// Iterate tool configurations.
    ///
    /// This returns `(&str, [ToolConfigWithDefaults])`, merging the global
    /// defaults into the tool configurations.
    pub fn iter(&self) -> impl Iterator<Item = (&str, ToolConfigWithDefaults)> {
        self.tools.iter().map(|(k, v)| {
            (k.as_str(), ToolConfigWithDefaults {
                tool: v.clone(),
                defaults: self.defaults.clone(),
            })
        })
    }

    /// Iterate tool configurations mutably.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&str, &mut ToolConfig)> {
        self.tools.iter_mut().map(|(k, v)| (k.as_str(), v))
    }

    /// Insert a tool configuration.
    pub fn insert(&mut self, name: String, tool: ToolConfig) {
        self.tools.insert(name, tool);
    }
}

impl Validator for ToolsConfig {
    /// Validate cross-field invariants on the tools configuration.
    fn validate(&self) -> Result<(), ConfigError> {
        reject_comma_in_tool_names(self)?;
        reject_access_on_non_local_tools(self)?;
        reject_tool_formatter_on_non_subprocess_tools(self)?;
        reject_size_threshold_below_minimum(self)
    }
}

/// Reject any finite `size_threshold` below [`SizeThreshold::MIN`].
///
/// A smaller threshold leaves no room for response content alongside the
/// truncation marker.
/// Rejecting `0` also avoids confusion with other settings where `0` disables a
/// limit.
fn reject_size_threshold_below_minimum(tools: &ToolsConfig) -> Result<(), ConfigError> {
    let thresholds = iter::once(("'*'", Some(tools.defaults.size_threshold))).chain(
        tools
            .tools
            .iter()
            .map(|(name, tool)| (name.as_str(), tool.size_threshold)),
    );

    for (name, threshold) in thresholds {
        let Some(size) = threshold.and_then(SizeThreshold::bytes) else {
            continue;
        };
        if size >= SizeThreshold::MIN {
            continue;
        }
        return Err(HandlerError::new(format!(
            "conversation.tools.{name}.size_threshold: `{size}` is below the minimum of `{}`; set \
             it to `\"unlimited\"` to disable truncation, or set `result = \"skip\"` to omit \
             responses",
            SizeThreshold::MIN
        ))
        .into());
    }
    Ok(())
}

/// Reject a tool whose name contains a comma.
///
/// The `--tool` and `--no-tool` flags read a comma as the separator between
/// tool names, so such a tool could never be enabled or disabled from the
/// command line.
fn reject_comma_in_tool_names(tools: &ToolsConfig) -> Result<(), ConfigError> {
    for name in tools.tools.keys() {
        if name.contains(',') {
            return Err(HandlerError::new(format!(
                "conversation.tools.{name}: a tool name cannot contain a comma, because `--tool` \
                 and `--no-tool` read it as a separator between names"
            ))
            .into());
        }
    }
    Ok(())
}

/// Reject `access` declared on a tool that does not run as a subprocess JP
/// starts.
///
/// `access` is the subprocess contract: it is compiled and handed to the local
/// command or command plugin, which self-checks it.
/// Builtin tools run in-process and MCP tools run on external servers, so
/// neither consumes `access` — accepting it there would create false
/// confidence in a security-relevant field.
///
/// Only grants written on the tool itself are rejected.
/// Naming a tool and giving it rules that cannot take effect is a mistake worth
/// reporting; the `'*'` defaults make no claim about any individual tool, so
/// they pass over builtin and MCP tools instead of failing the whole config.
fn reject_access_on_non_local_tools(tools: &ToolsConfig) -> Result<(), ConfigError> {
    for (name, tool) in tools.tools.iter() {
        if tool.access.is_none() {
            continue;
        }
        let kind = match tool.source {
            ToolSource::Local { .. } | ToolSource::CommandPlugin { .. } => continue,
            ToolSource::Builtin { .. } => "builtin",
            ToolSource::Mcp { .. } => "mcp",
        };
        return Err(HandlerError::new(format!(
            "conversation.tools.{name}: `access` is only supported on local and command plugin \
             tools, but '{name}' is a {kind} tool"
        ))
        .into());
    }
    Ok(())
}

/// Reject `style.parameters = "tool"` where it would reach a tool that does not
/// run as a subprocess JP starts.
///
/// The style asks the tool's command or plugin to format its own arguments.
/// A builtin or MCP tool has neither, so the call would be announced with no
/// arguments at all.
///
/// The `'*'` style reaches every tool that sets no style of its own, so it is
/// rejected only when such a tool is a builtin or MCP one.
fn reject_tool_formatter_on_non_subprocess_tools(tools: &ToolsConfig) -> Result<(), ConfigError> {
    let kind = |source: &ToolSource| match source {
        ToolSource::Local { .. } | ToolSource::CommandPlugin { .. } => None,
        ToolSource::Builtin { .. } => Some("builtin"),
        ToolSource::Mcp { .. } => Some("mcp"),
    };
    let defaults_format = tools.defaults.style.parameters == style::ParametersStyle::Tool;

    for (name, tool) in tools.tools.iter() {
        let Some(kind) = kind(&tool.source) else {
            continue;
        };

        match &tool.style {
            Some(style) if style.parameters == style::ParametersStyle::Tool => {
                return Err(HandlerError::new(format!(
                    "conversation.tools.{name}: `style.parameters = \"tool\"` is only supported \
                     on local and command plugin tools, but '{name}' is a {kind} tool"
                ))
                .into());
            }
            None if defaults_format => {
                return Err(HandlerError::new(format!(
                    "conversation.tools.'*'.style.parameters: `tool` is only supported on local \
                     and command plugin tools, but '{name}' is a {kind} tool that inherits it; \
                     set it on each tool instead"
                ))
                .into());
            }
            _ => {}
        }
    }
    Ok(())
}

/// Tools defaults configuration.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct ToolsDefaultsConfig {
    /// Default tool enablement, and which directives may change it.
    ///
    /// Applies to every tool that doesn't set its own `enable`.
    /// Accepts a bool (`true`/`false`), a legacy string (`"on"`, `"off"`,
    /// `"explicit"`, `"always"`), or a `{ state, allow_toggle }` table.
    /// When unset, tools fall back to enabled and freely toggleable.
    #[setting(nested)]
    pub enable: Option<EnableConfig>,

    /// How to run the tool.
    ///
    /// Defaults to `ask`.
    ///
    /// - `ask`: Ask for confirmation before running the tool.
    /// - `allow`: Run the tool without asking for confirmation.
    /// - `edit`: Open an editor to edit the tool call before running it.
    /// - `skip`: Skip running the tool.
    ///
    /// `unattended` is accepted as a deprecated spelling of `allow`.
    #[setting(default)]
    pub run: RunMode,

    /// When to run a tool's argument formatter relative to the approval prompt.
    ///
    /// Only affects `style.parameters` set to a command or to `tool`, both of
    /// which run a program to format the call.
    /// Built-in parameter styles (`json`, `function_call`, `off`) are pure
    /// transformations and always render before the prompt regardless of this
    /// field.
    ///
    /// - `ask`: Defer the formatter until after approval (safe default — keeps
    ///   an untrusted program from running unprompted).
    /// - `allow`: Run the formatter ahead of the approval prompt so the user
    ///   sees the rendered call before deciding.
    ///
    /// If unset, derives from `run`: `ask`, `edit` and `skip` map to `ask`;
    /// `allow` maps to `allow`.
    pub format: Option<FormatMode>,

    /// How to deliver the results of the tool to the assistant.
    ///
    /// - `allow`: Always deliver the results of the tool call.
    /// - `ask`: Ask for confirmation before delivering the results.
    /// - `edit`: Open an editor to edit the result before delivering it.
    /// - `skip`: Skip delivering the results.
    #[setting(default)]
    pub result: ResultMode,

    /// The response recorded for a tool call when the user cancels it without
    /// supplying a custom message.
    ///
    /// Applies to every tool that doesn't set its own
    /// `conversation.tools.<name>.cancellation_response`.
    ///
    /// If unset, defaults to a canned rejection notice telling the assistant
    /// the call was intentionally rejected and asking it to evaluate why.
    #[setting(default = default_cancellation_response)]
    pub cancellation_response: String,

    /// Maximum size of a tool response recorded in the conversation and sent to
    /// the assistant.
    ///
    /// Defaults to `"256KB"`.
    /// Accepts a binary size (`"512KB"`, `"1MB"`), a byte count, or
    /// `"unlimited"`.
    /// Values below `"1KB"` are rejected.
    ///
    /// The limit applies to the response text; images and other non-text
    /// content are not measured, and are dropped when the text is truncated.
    ///
    /// Responses exceeding this limit are truncated with a marker showing the
    /// original size and, unless the tool is hidden, a notice is printed to
    /// stderr.
    /// Terminal output is unaffected: the tool's `style` settings control how
    /// much of the original response is shown or linked.
    /// If the provider enforces a lower limit, that limit applies instead.
    ///
    /// Applies to every tool that doesn't set its own
    /// `conversation.tools.<name>.size_threshold`.
    #[setting(default = "256KB")]
    pub size_threshold: SizeThreshold,

    /// How to display the results of the tool in the terminal.
    #[setting(nested)]
    pub style: DisplayStyleConfig,

    /// Resource access grants for every local and command plugin tool that
    /// declares no `access` of its own.
    ///
    /// When absent, those tools keep unrestricted (but workspace-confined)
    /// access; declaring any rule here switches all of them to default-deny at
    /// once, per resource type.
    /// A tool that declares its own `conversation.tools.<name>.access` ignores
    /// this section entirely, so a tool that wants these rules plus one more
    /// restates them — including the resource types it isn't changing, since a
    /// tool declaring only `fs` rules also drops the `env` rules here.
    /// Builtin and MCP tools do not consume access grants and are unaffected.
    #[setting(nested)]
    pub access: Option<AccessConfig>,
}

/// Default `cancellation_response`: a canned rejection notice that asks the
/// assistant to reflect on why the tool call was cancelled.
#[expect(clippy::trivially_copy_pass_by_ref, clippy::unnecessary_wraps)]
fn default_cancellation_response(_: &()) -> schematic::TransformResult<Option<String>> {
    Ok(Some(
        "This tool request was intentionally rejected by the user. Please evaluate and either ask \
         the user why it was rejected, or infer the reason by looking at the historical messages \
         in the conversation."
            .to_owned(),
    ))
}

impl AssignKeyValue for PartialToolsDefaultsConfig {
    // qual:allow(complexity, max_cyclomatic=11) reason: "flat match mapping each config key to its field"
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            "enable" => self.enable = kv.try_some_object_bool_or_from_str(unknown)?,
            _ if kv.p("enable") => self.enable.assign(kv, unknown)?,
            "run" => self.run = kv.try_some_from_str()?,
            "format" => self.format = kv.try_some_from_str()?,
            "result" => self.result = kv.try_some_from_str()?,
            "cancellation_response" => self.cancellation_response = kv.try_some_string()?,
            "size_threshold" => self.size_threshold = kv.try_some_number_or_from_str()?,
            _ if kv.p("style") => self.style.assign(kv, unknown)?,
            _ if kv.p("access") => self.access.assign(kv, unknown)?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialToolsDefaultsConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            enable: delta_opt_partial(self.enable.as_ref(), next.enable),
            run: delta_opt(self.run.as_ref(), next.run),
            format: delta_opt(self.format.as_ref(), next.format),
            result: delta_opt(self.result.as_ref(), next.result),
            cancellation_response: delta_opt(
                self.cancellation_response.as_ref(),
                next.cancellation_response,
            ),
            size_threshold: delta_opt(self.size_threshold.as_ref(), next.size_threshold),
            style: self.style.delta(next.style),
            access: delta_opt_partial(self.access.as_ref(), next.access),
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        Self {
            enable: delta_opt_partial_at(
                &path(prefix, "enable"),
                self.enable.as_ref(),
                next.enable,
                unsets,
            ),
            run: delta_opt(self.run.as_ref(), next.run),
            format: delta_opt(self.format.as_ref(), next.format),
            result: delta_opt(self.result.as_ref(), next.result),
            cancellation_response: delta_opt(
                self.cancellation_response.as_ref(),
                next.cancellation_response,
            ),
            size_threshold: delta_opt(self.size_threshold.as_ref(), next.size_threshold),
            style: self
                .style
                .delta_with_unsets(next.style, &path(prefix, "style"), unsets),
            access: delta_opt_partial_at(
                &path(prefix, "access"),
                self.access.as_ref(),
                next.access,
                unsets,
            ),
        }
    }
}

impl FillDefaults for PartialToolsDefaultsConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            enable: self.enable.or(defaults.enable),
            run: self.run.or(defaults.run),
            format: self.format.or(defaults.format),
            result: self.result.or(defaults.result),
            cancellation_response: self
                .cancellation_response
                .or(defaults.cancellation_response),
            size_threshold: self.size_threshold.or(defaults.size_threshold),
            style: self.style.fill_from(defaults.style),
            access: self.access.or(defaults.access),
        }
    }
}

impl ToPartial for ToolsDefaultsConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            enable: partial_opt_config(self.enable.as_ref(), defaults.enable),
            run: partial_opt(&self.run, defaults.run),
            format: partial_opts(self.format.as_ref(), defaults.format),
            result: partial_opt(&self.result, defaults.result),
            cancellation_response: partial_opt(
                &self.cancellation_response,
                defaults.cancellation_response,
            ),
            size_threshold: partial_opt(&self.size_threshold, defaults.size_threshold),
            style: self.style.to_partial(),
            access: partial_opt_config(self.access.as_ref(), defaults.access),
        }
    }
}

/// Tool configuration.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct ToolConfig {
    /// The source of the tool.
    ///
    /// - `builtin`: Use a built-in tool.
    /// - `local`: Use a locally defined tool (shell command).
    /// - `mcp.<server>[.<tool>]`: Use a tool from an MCP server.
    /// - `plugin.command.<plugin>[.<tool>]`: Use a tool served by the command
    ///   plugin configured under `plugins.command.<plugin>`.
    ///   The plugin receives its `options` as this query resolved them.
    #[setting(required)]
    pub source: ToolSource,

    /// Whether the tool is enabled, and which directives may change that.
    ///
    /// Accepts a bool (`true`/`false`), a legacy string (`"on"`, `"off"`,
    /// `"explicit"`, `"always"`), or a `{ state, allow_toggle }` table.
    /// When unset, inherits from `[conversation.tools.'*']`, then falls back to
    /// enabled and freely toggleable.
    #[setting(nested)]
    pub enable: Option<EnableConfig>,

    /// The command to run.
    /// Only used for local tools.
    ///
    /// Can be a simple string (e.g. `ls -la`) or a structured object with
    /// `program`, `args`, and `shell` properties.
    #[setting(nested)]
    pub command: Option<CommandConfigOrString>,

    /// A short summary of what the tool does.
    ///
    /// This is always included in the tool definition sent to the LLM.
    /// It should be concise enough to give the LLM a general idea of the tool's
    /// purpose without consuming excessive context.
    ///
    /// If not set, falls back to [`description`].
    ///
    /// [`description`]: Self::description
    pub summary: Option<String>,

    /// The full description of the tool.
    ///
    /// This provides detailed information about the tool's behavior, arguments,
    /// and edge cases.
    /// It is NOT sent to the LLM by default, instead, it is made available on
    /// demand via the `describe_tools` built-in tool.
    ///
    /// This will override any existing description, such as the one from an MCP
    /// server, or a built-in tool.
    pub description: Option<String>,

    /// Usage examples for the tool.
    ///
    /// Like `description`, examples are loaded on demand via `describe_tools`
    /// rather than being sent in every request.
    pub examples: Option<String>,

    /// The parameters expected by the tool.
    ///
    /// For `local` tools, omitting this will result in a tool that takes no
    /// parameters.
    /// For `mcp` or `builtin` tools, omitting this keeps the original
    /// parameters from the tool definition, but you can override existing
    /// parameters by specifying them here.
    ///
    /// Overriding parameters is allowed in narrow cases, such as flipping an
    /// argument from optional to required, defining an enumeration of allowed
    /// values, or forcing a specific value by setting a single enum value.
    /// You CANNOT change the type of the argument, its name, or any other
    /// properties that would break the tool's original argument expectations.
    ///
    /// Entries merge by key, so a parameter narrowed in a later layer joins the
    /// ones an earlier layer set.
    /// Declare the map as `{ value = { … }, strategy = "replace" }` to drop
    /// them instead.
    #[setting(nested, merge = map_with_strategy)]
    pub parameters: MergeableMap<ToolParameterConfig>,

    /// How to run the tool.
    ///
    /// Overrides the global default.
    pub run: Option<RunMode>,

    /// When to run the tool's argument formatter relative to the approval
    /// prompt.
    ///
    /// Only affects `style.parameters` set to a command or to `tool`; see
    /// `conversation.tools.'*'.format` for details.
    ///
    /// Overrides the global default.
    /// If unset, derives from `run`: `ask`, `edit` and `skip` map to `ask`;
    /// `allow` maps to `allow`.
    pub format: Option<FormatMode>,

    /// How to deliver the results of the tool to the assistant.
    ///
    /// Overrides the global default.
    pub result: Option<ResultMode>,

    /// The response recorded for this tool's call when the user cancels it
    /// without supplying a custom message.
    ///
    /// Overrides the global default.
    pub cancellation_response: Option<String>,

    /// Maximum size of a response from this tool recorded in the conversation
    /// and sent to the assistant.
    ///
    /// Accepts a binary size (`"512KB"`, `"1MB"`), a byte count, or
    /// `"unlimited"`.
    ///
    /// Overrides the global default (`conversation.tools.'*'.size_threshold`).
    pub size_threshold: Option<SizeThreshold>,

    /// How to display the results of the tool in the terminal.
    ///
    /// Overrides the global default field by field: keys set here win, keys
    /// left out take their value from `conversation.tools.'*'.style`.
    /// The error overlay lives at `style.error.*` (see
    /// [`DisplayStyleConfig::error`]).
    #[setting(nested)]
    pub style: Option<DisplayStyleConfig>,

    /// Configuration for questions that the tool may ask during execution.
    ///
    /// Question IDs are defined by the tool implementation and should be
    /// documented by the tool.
    /// For example, `fs_create_file` uses `overwrite_file` when a file already
    /// exists.
    ///
    /// Entries merge by key, so a question configured in a later layer joins
    /// the ones an earlier layer set.
    /// Declare the map as `{ value = { … }, strategy = "replace" }` to drop
    /// them instead.
    #[setting(nested, merge = map_with_strategy)]
    pub questions: MergeableMap<QuestionConfig>,

    /// Per-tool options passed to the tool at runtime.
    ///
    /// A free-form map of key-value pairs that configure tool behavior.
    /// Each tool defines its own supported options and defaults.
    /// Unknown options are silently forwarded.
    ///
    /// Entries merge by key, so an option set in a later layer joins the ones
    /// an earlier layer set.
    /// Declare the map as `{ value = { … }, strategy = "replace" }` to drop
    /// them instead.
    #[setting(nested, merge = map_with_strategy)]
    pub options: MergeableMap<JsonValue>,

    /// Resource access grants for the tool.
    ///
    /// `access.fs` declares which workspace-relative paths the tool may touch
    /// and what it may do there; `access.env` declares which environment
    /// variables it may read.
    /// When `access.fs` is absent, the tool keeps unrestricted (but
    /// workspace-confined) filesystem access; declaring any rule switches the
    /// tool to default-deny.
    #[setting(nested)]
    pub access: Option<AccessConfig>,

    /// Whether one call to this tool may carry several independent operations.
    ///
    /// When set, the tool's arguments are wrapped in an `ops` array whose
    /// elements each hold one complete set of the tool's own arguments.
    /// JP runs them as separate calls and folds the results into one response;
    /// the tool itself still receives one operation at a time.
    ///
    /// Accepts a bool or a `{ enabled, concurrency, on_error }` table.
    /// When unset, the tool takes one operation per call.
    #[setting(nested)]
    pub fan_out: Option<FanOutConfig>,
}

impl AssignKeyValue for PartialToolConfig {
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            "source" => self.source = kv.try_some_from_str()?,
            "enable" => self.enable = kv.try_some_object_bool_or_from_str(unknown)?,
            _ if kv.p("enable") => self.enable.assign(kv, unknown)?,
            _ if kv.p("command") => self.command.assign(kv, unknown)?,
            "summary" => self.summary = kv.try_some_string()?,
            "description" => self.description = kv.try_some_string()?,
            "examples" => self.examples = kv.try_some_string()?,
            _ if kv.p("parameters") => {
                kv.assign_to_mergeable_entry(&mut self.parameters, unknown)?;
            }
            "run" => self.run = kv.try_some_from_str()?,
            "format" => self.format = kv.try_some_from_str()?,
            "result" => self.result = kv.try_some_from_str()?,
            "cancellation_response" => self.cancellation_response = kv.try_some_string()?,
            "size_threshold" => self.size_threshold = kv.try_some_number_or_from_str()?,
            _ if kv.p("style") => self.style.assign(kv, unknown)?,
            "questions" => self.questions = kv.try_object(unknown)?,
            _ if kv.p("options") => kv.assign_to_mergeable_entry(&mut self.options, unknown)?,
            _ if kv.p("access") => self.access.assign(kv, unknown)?,
            "fan_out" => self.fan_out = kv.try_some_object_bool_or_from_str(unknown)?,
            _ if kv.p("fan_out") => self.fan_out.assign(kv, unknown)?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialToolConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            source: delta_opt(self.source.as_ref(), next.source),
            enable: delta_opt_partial(self.enable.as_ref(), next.enable),
            command: delta_opt_partial(self.command.as_ref(), next.command),
            summary: delta_opt(self.summary.as_ref(), next.summary),
            description: delta_opt(self.description.as_ref(), next.description),
            examples: delta_opt(self.examples.as_ref(), next.examples),
            parameters: delta_mergeable_map(&self.parameters, next.parameters),
            run: delta_opt(self.run.as_ref(), next.run),
            format: delta_opt(self.format.as_ref(), next.format),
            result: delta_opt(self.result.as_ref(), next.result),
            cancellation_response: delta_opt(
                self.cancellation_response.as_ref(),
                next.cancellation_response,
            ),
            size_threshold: delta_opt(self.size_threshold.as_ref(), next.size_threshold),
            style: delta_opt_partial(self.style.as_ref(), next.style),
            questions: delta_mergeable_map(&self.questions, next.questions),
            options: delta_mergeable_value_map(&self.options, next.options),
            access: delta_opt_partial(self.access.as_ref(), next.access),
            fan_out: delta_opt_partial(self.fan_out.as_ref(), next.fan_out),
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        Self {
            source: delta_opt(self.source.as_ref(), next.source),
            enable: delta_opt_partial_at(
                &path(prefix, "enable"),
                self.enable.as_ref(),
                next.enable,
                unsets,
            ),
            command: delta_opt_partial_at(
                &path(prefix, "command"),
                self.command.as_ref(),
                next.command,
                unsets,
            ),
            summary: delta_opt(self.summary.as_ref(), next.summary),
            description: delta_opt(self.description.as_ref(), next.description),
            examples: delta_opt(self.examples.as_ref(), next.examples),
            parameters: delta_mergeable_map_at(
                &path(prefix, "parameters"),
                &self.parameters,
                next.parameters,
                unsets,
            ),
            run: delta_opt(self.run.as_ref(), next.run),
            format: delta_opt(self.format.as_ref(), next.format),
            result: delta_opt(self.result.as_ref(), next.result),
            cancellation_response: delta_opt(
                self.cancellation_response.as_ref(),
                next.cancellation_response,
            ),
            size_threshold: delta_opt_at(
                &path(prefix, "size_threshold"),
                self.size_threshold.as_ref(),
                next.size_threshold,
                unsets,
            ),
            style: delta_opt_partial_at(
                &path(prefix, "style"),
                self.style.as_ref(),
                next.style,
                unsets,
            ),
            questions: delta_mergeable_map_at(
                &path(prefix, "questions"),
                &self.questions,
                next.questions,
                unsets,
            ),
            options: delta_mergeable_value_map_at(
                &path(prefix, "options"),
                &self.options,
                next.options,
                unsets,
            ),
            access: delta_opt_partial_at(
                &path(prefix, "access"),
                self.access.as_ref(),
                next.access,
                unsets,
            ),
            fan_out: delta_opt_partial_at(
                &path(prefix, "fan_out"),
                self.fan_out.as_ref(),
                next.fan_out,
                unsets,
            ),
        }
    }
}

impl ToPartial for ToolConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            source: partial_opt(&self.source, defaults.source),
            enable: partial_opt_config(self.enable.as_ref(), defaults.enable),
            command: partial_opt_config(self.command.as_ref(), defaults.command),
            summary: partial_opts(self.summary.as_ref(), defaults.summary),
            description: partial_opts(self.description.as_ref(), defaults.description),
            examples: partial_opts(self.examples.as_ref(), defaults.examples),
            // Per key rather than `replace`: an entry a later layer adds still
            // reaches a conversation created before it existed.
            parameters: map_to_partial_per_key(self.parameters.iter()),
            run: partial_opts(self.run.as_ref(), defaults.run),
            format: partial_opts(self.format.as_ref(), defaults.format),
            result: partial_opts(self.result.as_ref(), defaults.result),
            cancellation_response: partial_opts(
                self.cancellation_response.as_ref(),
                defaults.cancellation_response,
            ),
            size_threshold: partial_opts(self.size_threshold.as_ref(), defaults.size_threshold),
            style: partial_opt_config(self.style.as_ref(), defaults.style),
            questions: map_to_partial_per_key(self.questions.iter()),
            options: MergeableMap::Map(
                self.options
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            ),
            access: partial_opt_config(self.access.as_ref(), defaults.access),
            fan_out: partial_opt_config(self.fan_out.as_ref(), defaults.fan_out),
        }
    }
}

/// Overrides for one tool parameter.
///
/// MCP parameters inherit unset fields from the server's schema.
/// Local and built-in parameters must set `type` and define complete array and
/// object shapes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Config)]
#[config(rename_all = "snake_case")]
pub struct ToolParameterConfig {
    /// The type of the parameter.
    ///
    /// MCP tools inherit this from the server.
    /// A parameter the server declares without a type accepts any JSON value;
    /// set a type here to narrow it.
    /// Local and built-in tools must set it explicitly.
    #[setting(nested)]
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<OneOrManyTypes>,

    /// The value used when the argument is omitted.
    ///
    /// MCP tools inherit the server's default when unset.
    /// Local and built-in tools have no default when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,

    /// Whether the parameter is required.
    ///
    /// MCP parameters inherit the server's requirement when unset.
    /// Local and built-in parameters default to optional.
    /// A requirement declared by an MCP server cannot be removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,

    /// A short summary of the parameter.
    ///
    /// This is included in the schema sent to the LLM.
    /// When unset, `description` is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,

    /// The full description of the parameter.
    ///
    /// Detailed usage information loaded on demand via `describe_tools`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,

    /// Usage examples for the parameter.
    ///
    /// Loaded on demand via `describe_tools`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub examples: Option<String>,

    /// Values accepted by the parameter.
    ///
    /// MCP tools inherit the server's enum when unset.
    /// Local and built-in tools accept any value matching `type` when unset.
    /// Set this to an empty array to remove an inherited enum.
    ///
    /// For array elements, set `items.enum`.
    /// An enum on the array itself must contain complete arrays, for example
    /// `enum = [["one"], ["two", "three"]]`.
    #[serde(default, rename = "enum", skip_serializing_if = "Option::is_none")]
    pub enumeration: Option<Vec<Value>>,

    /// Constraints applied to every array element.
    ///
    /// MCP tools inherit `items` when unset.
    /// Local and built-in array parameters must define it.
    #[setting(nested)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[expect(clippy::use_self, reason = "macro can't resolve `Self`")]
    pub items: Option<Box<ToolParameterConfig>>,

    /// Constraints for fields of an object parameter.
    ///
    /// MCP properties are merged by name.
    /// Entries here may narrow nested fields or add fields to local and
    /// built-in object parameters.
    ///
    /// Entries merge by key, so a property narrowed in a later layer joins the
    /// ones an earlier layer set.
    /// Declare the map as `{ value = { … }, strategy = "replace" }` to drop
    /// them instead.
    #[setting(nested, merge = map_with_strategy)]
    #[serde(default, skip_serializing_if = "MergeableMap::is_empty")]
    #[expect(clippy::use_self, reason = "macro can't resolve `Self`")]
    pub properties: MergeableMap<ToolParameterConfig>,
}

impl AssignKeyValue for PartialToolParameterConfig {
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            "type" => self.kind = kv.try_some_value(unknown)?,
            "default" => self.default = kv.try_some_value(unknown)?,
            "required" => self.required = kv.try_some_bool()?,
            "summary" => self.summary = kv.try_some_string()?,
            "description" => self.description = kv.try_some_string()?,
            "examples" => self.examples = kv.try_some_string()?,
            // Elements are whatever the parameter accepts, so they are carried
            // as they arrive rather than parsed into a type.
            _ if kv.p("enum") => {
                kv.try_some_vec(&mut self.enumeration, |kv| Ok(kv.value.into_value()))?;
            }
            _ if kv.p("items") => self.items.assign(kv, unknown)?,
            _ if kv.p("properties") => {
                kv.assign_to_mergeable_entry(&mut self.properties, unknown)?;
            }
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialToolParameterConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            kind: delta_opt_partial(self.kind.as_ref(), next.kind),
            default: delta_opt(self.default.as_ref(), next.default),
            required: delta_opt(self.required.as_ref(), next.required),
            summary: delta_opt(self.summary.as_ref(), next.summary),
            description: delta_opt(self.description.as_ref(), next.description),
            examples: delta_opt(self.examples.as_ref(), next.examples),
            // `enum` replaces on merge rather than appending, so a change to
            // any element has to record the whole list.
            enumeration: delta_opt(self.enumeration.as_ref(), next.enumeration),
            items: delta_opt(self.items.as_ref(), next.items),
            properties: delta_mergeable_map(&self.properties, next.properties),
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        Self {
            kind: delta_opt_partial_at(
                &path(prefix, "type"),
                self.kind.as_ref(),
                next.kind,
                unsets,
            ),
            default: delta_opt_at(
                &path(prefix, "default"),
                self.default.as_ref(),
                next.default,
                unsets,
            ),
            required: delta_opt_at(
                &path(prefix, "required"),
                self.required.as_ref(),
                next.required,
                unsets,
            ),
            summary: delta_opt_at(
                &path(prefix, "summary"),
                self.summary.as_ref(),
                next.summary,
                unsets,
            ),
            description: delta_opt_at(
                &path(prefix, "description"),
                self.description.as_ref(),
                next.description,
                unsets,
            ),
            examples: delta_opt_at(
                &path(prefix, "examples"),
                self.examples.as_ref(),
                next.examples,
                unsets,
            ),
            enumeration: delta_opt_at(
                &path(prefix, "enum"),
                self.enumeration.as_ref(),
                next.enumeration,
                unsets,
            ),
            items: delta_opt_at(
                &path(prefix, "items"),
                self.items.as_ref(),
                next.items,
                unsets,
            ),
            properties: delta_mergeable_map_at(
                &path(prefix, "properties"),
                &self.properties,
                next.properties,
                unsets,
            ),
        }
    }
}

impl ToPartial for ToolParameterConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            kind: self.kind.as_ref().map(ToPartial::to_partial),
            default: partial_opts(self.default.as_ref(), defaults.default),
            required: partial_opts(self.required.as_ref(), defaults.required),
            summary: partial_opts(self.summary.as_ref(), defaults.summary),
            description: partial_opts(self.description.as_ref(), defaults.description),
            examples: partial_opts(self.examples.as_ref(), defaults.examples),
            enumeration: self.enumeration.clone(),
            items: self.items.as_ref().map(|v| Box::new(v.to_partial())),
            properties: map_to_partial_per_key(self.properties.iter()),
        }
    }
}

/// A type that can be either a single type or a list of types.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Config)]
#[serde(untagged)]
pub enum OneOrManyTypes {
    /// A single type.
    #[setting(empty)]
    One(String),

    /// A list of types.
    Many(Vec<String>),
}

impl PartialConfigDelta for PartialOneOrManyTypes {
    fn delta(&self, next: Self) -> Self {
        match (self, next) {
            (Self::Many(prev), Self::Many(next)) => Self::Many(delta_vec(prev, next)),
            (_, next) => next,
        }
    }
}

impl ToPartial for OneOrManyTypes {
    fn to_partial(&self) -> Self::Partial {
        match self {
            Self::One(v) => Self::Partial::One(v.to_owned()),
            Self::Many(v) => Self::Partial::Many(v.to_owned()),
        }
    }
}

impl From<String> for OneOrManyTypes {
    fn from(s: String) -> Self {
        Self::One(s)
    }
}

impl From<Vec<String>> for OneOrManyTypes {
    fn from(v: Vec<String>) -> Self {
        Self::Many(v)
    }
}

impl OneOrManyTypes {
    /// Return whether the type can be the given type.
    #[must_use]
    pub fn has_type(&self, type_: &str) -> bool {
        match self {
            Self::One(v) => v.as_str() == type_,
            Self::Many(v) => v.iter().any(|v| v == type_),
        }
    }
}

/// The source of a tool.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolSource {
    /// Use a built-in tool.
    Builtin {
        /// The name of the tool to use.
        ///
        /// If not specified, it is inferred from the key in the
        /// [`super::ConversationConfig::tools`] map.
        tool: Option<String>,
    },

    /// Use a locally defined tool.
    Local {
        /// The name of the tool to use.
        ///
        /// If not specified, it is inferred from the key in the
        /// [`super::ConversationConfig::tools`] map.
        /// Setting it renames the tool for the assistant while the command
        /// still receives the name its own dispatch expects, so a binary
        /// serving several tools can be reached under shorter names.
        tool: Option<String>,
    },

    /// Use a tool from a MCP server.
    Mcp {
        /// The name of the MCP server that contains the tool.
        ///
        /// The server name is required — the source string must be of the form
        /// `mcp.<server>` or `mcp.<server>.<tool>`.
        /// The legacy shapes `mcp` and `mcp..<tool>` are rejected because the
        /// implicit cross-server lookup they enabled was both order-dependent
        /// (whichever server happened to be iterated first) and incompatible
        /// with optional MCP servers (a failed candidate would abort the whole
        /// resolution).
        server: String,

        /// The name of the tool to use.
        ///
        /// If not specified, it is inferred from the key in the
        /// [`super::ConversationConfig::tools`] map.
        tool: Option<String>,
    },

    /// Use a tool served by a command plugin: `plugin.command.<plugin>`.
    ///
    /// The host runs the plugin itself and hands it the plugin's options from
    /// the query's resolved configuration, so the tool sees the same
    /// `plugins.command.<plugin>.options` the query does.
    CommandPlugin {
        /// The plugin serving the tool, as named under `plugins.command`.
        plugin: String,

        /// The name the plugin knows the tool by.
        ///
        /// If not specified, it is inferred from the key in the
        /// [`super::ConversationConfig::tools`] map.
        tool: Option<String>,
    },
}

impl<'de> Deserialize<'de> for ToolSource {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

impl Serialize for ToolSource {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let s = match self {
            Self::Builtin { tool } => tool
                .as_ref()
                .map_or_else(|| "builtin".to_string(), |tool| format!("builtin.{tool}")),
            Self::Local { tool } => tool
                .as_ref()
                .map_or_else(|| "local".to_string(), |tool| format!("local.{tool}")),
            Self::Mcp { server, tool } => {
                let mut s = format!("mcp.{server}");
                if let Some(tool) = tool {
                    s.push('.');
                    s.push_str(tool);
                }
                s
            }
            Self::CommandPlugin { plugin, tool } => tool.as_ref().map_or_else(
                || format!("plugin.command.{plugin}"),
                |tool| format!("plugin.command.{plugin}.{tool}"),
            ),
        };
        serializer.serialize_str(&s)
    }
}

impl FromStr for ToolSource {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (source, tool) = s
            .split_once('.')
            .map(|(a, b)| (a, Some(b.to_owned())))
            .unwrap_or((s, None));
        match source {
            "builtin" => Ok(Self::Builtin { tool }),
            "local" => Ok(Self::Local { tool }),
            "mcp" => {
                let Some(rest) = tool else {
                    return Err("MCP tool source must name a server: use `mcp.<server>` or \
                                `mcp.<server>.<tool>` (legacy `mcp` is no longer accepted)."
                        .to_owned());
                };

                let (server, tool) = match rest.split_once('.') {
                    Some((server, tool)) => (server.to_owned(), Some(tool.to_owned())),
                    None => (rest, None),
                };

                if server.is_empty() {
                    return Err("MCP tool source must name a server: use `mcp.<server>` or \
                                `mcp.<server>.<tool>` (legacy `mcp..<tool>` is no longer \
                                accepted)."
                        .to_owned());
                }

                Ok(Self::Mcp { server, tool })
            }
            "plugin" => {
                let rest = tool.unwrap_or_default();
                let (kind, rest) = rest.split_once('.').unwrap_or((rest.as_str(), ""));
                match kind {
                    "" | "command" => {}
                    kind => return Err(format!("Unknown plugin kind: {kind}, must be: command")),
                }

                let (plugin, tool) = match rest.split_once('.') {
                    Some((plugin, tool)) => (plugin.to_owned(), Some(tool.to_owned())),
                    None => (rest.to_owned(), None),
                };
                if plugin.is_empty() {
                    return Err("A plugin tool source must name the plugin: use \
                                `plugin.command.<plugin>` or `plugin.command.<plugin>.<tool>`."
                        .to_owned());
                }

                Ok(Self::CommandPlugin { plugin, tool })
            }
            _ => Err(format!(
                "Unknown tool source: {source}, must be one of: builtin, local, mcp, plugin"
            )),
        }
    }
}

impl ToolSource {
    /// Return whether the tool is from an MCP server.
    #[must_use]
    pub const fn is_mcp(&self) -> bool {
        matches!(self, Self::Mcp { .. })
    }

    /// Return whether the tool runs as a subprocess JP starts: a local command
    /// or a command plugin.
    ///
    /// These are the tools `access` grants apply to, because they receive the
    /// compiled policy and enforce it.
    #[must_use]
    pub const fn is_subprocess(&self) -> bool {
        matches!(self, Self::Local { .. } | Self::CommandPlugin { .. })
    }

    /// Return the custom name of the tool, if any.
    #[must_use]
    pub fn tool_name(&self) -> Option<&str> {
        match self {
            Self::Builtin { tool }
            | Self::Local { tool }
            | Self::Mcp { tool, .. }
            | Self::CommandPlugin { tool, .. } => tool.as_deref(),
        }
    }
}

impl schematic::Schematic for ToolSource {
    fn schema_name() -> Option<String> {
        Some("tool_source".to_owned())
    }

    fn build_schema(mut schema: schematic::SchemaBuilder) -> schematic::Schema {
        // The four prefixes are the whole vocabulary, and `mcp` and `plugin`
        // require a name after them. A bare string would accept
        // `source = "nonsense"`, which `FromStr` rejects.
        let mut schema = schema.string(schematic::schema::StringType {
            pattern: Some(
                r"^(builtin|local)(\..+)?$|^(mcp|plugin\.command)\.[^.]+(\..+)?$".to_owned(),
            ),
            ..schematic::schema::StringType::default()
        });
        schema.set_description(
            "Where a tool comes from: `builtin[.<tool>]`, `local[.<tool>]`, \
             `mcp.<server>[.<tool>]`, or `plugin.command.<plugin>[.<tool>]`.",
        );
        schema
    }
}

/// The run mode of a tool.
#[derive(Debug, Clone, Copy, PartialEq, Default, ConfigEnum)]
#[config(rename_all = "lowercase", serde_as_string)]
pub enum RunMode {
    /// Ask for confirmation before running the tool.
    #[default]
    Ask,

    /// Run the tool without asking for confirmation.
    #[variant(deprecated_aliases("unattended"))]
    Allow,

    /// Open an editor to edit the tool call before running it.
    Edit,

    /// Skip running the tool.
    Skip,
}

/// When to run a tool's argument formatter (custom-style parameter render).
///
/// This controls whether the formatter — which may make read-only network
/// calls or other side-effect-free I/O to render the rendered tool call — runs
/// *before* the user is asked for permission, or *after*.
///
/// `Ask` defers rendering until after approval (safe default for untrusted
/// tools).
/// `Allow` runs the formatter up front, so the rendered output appears in the
/// approval prompt — the user makes their decision based on the rendered call,
/// not raw arguments.
///
/// **Contract**: Tools that opt into `Allow` MUST be side-effect-free in format
/// mode.
/// They MAY make read-only network calls.
/// They MUST NOT mutate any state, write files, or send notifications.
#[derive(Debug, Clone, Copy, PartialEq, Default, ConfigEnum)]
#[config(rename_all = "lowercase", serde_as_string)]
pub enum FormatMode {
    /// Defer formatter execution until after approval.
    ///
    /// Safe default: an untrusted tool's formatter cannot run before the user
    /// has explicitly approved running the tool.
    #[default]
    Ask,

    /// Run the formatter ahead of the approval prompt.
    ///
    /// Only set this for trusted, side-effect-free formatters.
    /// The user sees the rendered tool call before deciding whether to approve.
    #[variant(deprecated_aliases("unattended"))]
    Allow,
}

/// How to deliver the results of the tool to the assistant.
#[derive(Debug, Clone, Copy, PartialEq, Default, ConfigEnum)]
#[config(rename_all = "lowercase", serde_as_string)]
pub enum ResultMode {
    /// Always deliver the results of the tool call.
    #[default]
    #[variant(deprecated_aliases("unattended"))]
    Allow,

    /// Ask for confirmation before delivering the results of the tool call.
    Ask,

    /// Open an editor to edit the tool call result before delivering it.
    Edit,

    /// Skip delivering the results of the tool call.
    Skip,
}

/// Tool configuration with global defaults.
#[derive(Debug, Clone)]
pub struct ToolConfigWithDefaults {
    /// The tool configuration.
    tool: ToolConfig,

    /// The global defaults.
    defaults: ToolsDefaultsConfig,
}

impl ToolConfigWithDefaults {
    /// Return the resolved [`Enable`] for this tool.
    ///
    /// Fills each field from the per-tool config, then the global defaults,
    /// then the hardcoded fallback (`state = true`, `allow_toggle = any`).
    ///
    /// A per-tool `#[setting(default = true)]` would not work here: the schema
    /// default is keyed by field, not by map entry, so an entry that omits
    /// `enable` has no per-entry default to fall back on.
    /// The fallback is applied at resolution time instead.
    #[must_use]
    pub fn effective_enable(&self) -> Enable {
        let tool = self
            .tool
            .enable
            .as_ref()
            .map_or_default(ToPartial::to_partial);
        let defaults = self
            .defaults
            .enable
            .as_ref()
            .map_or_default(ToPartial::to_partial);
        tool.effective(&defaults)
    }

    /// Return whether the tool is effectively enabled.
    ///
    /// If neither the tool nor the global defaults set a value, the tool is
    /// enabled.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.effective_enable().is_enabled()
    }

    /// Return the command to run the tool.
    #[must_use]
    pub fn command(&self) -> Option<CommandConfig> {
        self.tool
            .command
            .clone()
            .map(CommandConfigOrString::command)
    }

    /// Return the source of the tool.
    #[must_use]
    pub const fn source(&self) -> &ToolSource {
        &self.tool.source
    }

    /// Return the summary of the tool.
    ///
    /// Falls back to [`description`] if no summary is set.
    ///
    /// [`description`]: Self::description
    #[must_use]
    pub fn summary(&self) -> Option<&str> {
        self.tool
            .summary
            .as_deref()
            .or(self.tool.description.as_deref())
    }

    /// Return the full description of the tool.
    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.tool.description.as_deref()
    }

    /// Return the usage examples of the tool.
    #[must_use]
    pub fn examples(&self) -> Option<&str> {
        self.tool.examples.as_deref()
    }

    /// Return the parameters of the tool.
    #[must_use]
    pub fn parameters(&self) -> &IndexMap<String, ToolParameterConfig> {
        &self.tool.parameters
    }

    /// Return the run mode of the tool.
    #[must_use]
    pub fn run(&self) -> RunMode {
        self.tool.run.unwrap_or(self.defaults.run)
    }

    /// Return a mutable reference to the run mode of the tool.
    #[must_use]
    pub fn run_mut(&mut self) -> &mut RunMode {
        self.tool.run.get_or_insert(self.defaults.run)
    }

    /// Return the format mode of the tool.
    ///
    /// Only affects a parameters style that runs a formatter: a configured
    /// command or the tool itself (see
    /// [`style::ParametersStyle::runs_formatter`]).
    /// Built-in parameter styles (`json`, `function_call`, `off`) are pure
    /// transformations and always render before the approval prompt regardless
    /// of this value — see [`ToolsDefaultsConfig::format`] for the full
    /// contract.
    ///
    /// If neither the tool nor the global defaults set a `format` value, the
    /// mode is derived from [`run`]: `Ask`/`Edit`/`Skip` map to
    /// `FormatMode::Ask` (custom formatter runs after approval, safe default
    /// for an untrusted shell command; `Skip` is grouped here so we don't run a
    /// formatter for a tool that's about to be discarded); `Allow` maps to
    /// `FormatMode::Allow` (the tool was already going to run without an
    /// approval prompt anyway).
    ///
    /// [`run`]: Self::run
    #[must_use]
    pub fn format(&self) -> FormatMode {
        self.tool
            .format
            .or(self.defaults.format)
            .unwrap_or_else(|| match self.run() {
                // `Skip` would run the formatter and then immediately
                // discard the tool, leaving an orphan preview on screen.
                // Default to `Ask` so the formatter only runs when the
                // tool is actually going to be invoked.
                RunMode::Ask | RunMode::Edit | RunMode::Skip => FormatMode::Ask,
                RunMode::Allow => FormatMode::Allow,
            })
    }

    /// Return the result mode of the tool.
    #[must_use]
    pub fn result(&self) -> ResultMode {
        self.tool.result.unwrap_or(self.defaults.result)
    }

    /// Return a mutable reference to the result mode of the tool.
    #[must_use]
    pub fn result_mut(&mut self) -> &mut ResultMode {
        self.tool.result.get_or_insert(self.defaults.result)
    }

    /// Return the cancellation response of the tool: the message recorded for
    /// the tool call when the user cancels it without supplying a custom
    /// message.
    #[must_use]
    pub fn cancellation_response(&self) -> &str {
        self.tool
            .cancellation_response
            .as_deref()
            .unwrap_or(&self.defaults.cancellation_response)
    }

    /// Return the effective `size_threshold` for this tool, falling back to the
    /// global default.
    #[must_use]
    pub fn size_threshold(&self) -> SizeThreshold {
        self.tool
            .size_threshold
            .unwrap_or(self.defaults.size_threshold)
    }

    /// Return the display style of the tool.
    ///
    /// Fields the tool does not set carry the value from the global `*`
    /// defaults, so the returned style is already fully resolved.
    #[must_use]
    pub fn style(&self) -> &DisplayStyleConfig {
        self.tool.style.as_ref().unwrap_or(&self.defaults.style)
    }

    /// Return the questions configuration of the tool.
    #[must_use]
    pub fn questions(&self) -> &IndexMap<String, QuestionConfig> {
        &self.tool.questions
    }

    /// Return the per-tool options map.
    #[must_use]
    pub fn options(&self) -> &IndexMap<String, JsonValue> {
        &self.tool.options
    }

    /// Return the resource access grants that apply to the tool.
    ///
    /// A tool declaring its own rules uses them whole; a local or command
    /// plugin tool declaring none inherits `conversation.tools.'*'.access`.
    /// The two are never combined, and the block moves as a unit: a tool
    /// declaring only `fs` rules also drops the `'*'` block's `env` rules.
    ///
    /// Builtin and MCP tools inherit nothing: access grants are the subprocess
    /// contract, and a `'*'` block says nothing about tools that cannot consume
    /// it.
    /// Returns `None` when no scope applies, meaning unrestricted (but
    /// workspace-confined) access.
    #[must_use]
    pub fn access(&self) -> Option<&AccessConfig> {
        if let Some(access) = self.tool.access.as_ref().filter(|v| !v.is_empty()) {
            return Some(access);
        }

        if self.tool.source.is_subprocess() {
            return self.defaults.access.as_ref().filter(|v| !v.is_empty());
        }

        None
    }

    /// Return the fan-out policy for the tool, or `None` when one call carries
    /// exactly one operation.
    ///
    /// Read from the tool's own config only.
    /// There is no `'*'` default: fan-out changes the shape of a tool's
    /// arguments, and a blanket key would rewrite the schema of every tool at
    /// once, including the ones already shaped to take many targets in a single
    /// call.
    #[must_use]
    pub fn fan_out(&self) -> Option<FanOut> {
        self.tool.fan_out.as_ref()?.to_partial().effective()
    }

    /// Return the question target for the given question ID.
    #[must_use]
    pub fn question_target(&self, question_id: &str) -> Option<&QuestionTarget> {
        self.tool.questions.get(question_id).map(|q| &q.target)
    }

    /// Get an automated answer for a question.
    ///
    /// Returns the configured answer if one exists for the given question ID,
    /// otherwise returns `None`.
    #[must_use]
    pub fn get_answer(&self, question_id: &str) -> Option<&Value> {
        self.tool
            .questions
            .get(question_id)
            .and_then(|q| q.answer.as_ref())
    }
}

/// Question configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Config)]
#[config(rename_all = "snake_case")]
pub struct QuestionConfig {
    /// The target of the question.
    ///
    /// This determines whether the question is asked interactively to the user,
    /// or sent to the assistant to be answered.
    pub target: QuestionTarget,

    /// The fixed answer to the question.
    ///
    /// If set, the question is never presented to the target: when the tool
    /// asks it, the configured value is supplied automatically (no prompt is
    /// shown and no assistant round-trip happens) and the tool is re-invoked
    /// with the answer.
    /// The exchange is still recorded in the conversation as an inquiry
    /// request/response pair.
    // TODO: We should add an enumeration of possible options:
    //
    // - Fixed answer
    // - Prompt once per turn
    // - Prompt once per conversation
    pub answer: Option<Value>,
}

impl PartialConfigDelta for PartialQuestionConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            target: delta_opt(self.target.as_ref(), next.target),
            answer: delta_opt(self.answer.as_ref(), next.answer),
        }
    }
}

impl ToPartial for QuestionConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            target: partial_opt(&self.target, defaults.target),
            answer: partial_opts(self.answer.as_ref(), defaults.answer),
        }
    }
}

/// The target of a question.
///
/// Accepts a string (`"user"` or `"assistant"`) or a map with assistant config
/// overrides for the inquiry model.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum QuestionTarget {
    /// Ask the question to the user.
    #[default]
    User,

    /// Ask the question to the assistant.
    ///
    /// The partial config overrides the global inquiry config, which in turn
    /// overrides the parent assistant config.
    /// An empty partial (all `None`) means "use global inquiry defaults."
    Assistant(Box<PartialAssistantConfig>),
}

impl QuestionTarget {
    /// Returns `true` if the target is the user.
    #[must_use]
    pub const fn is_user(&self) -> bool {
        matches!(self, Self::User)
    }

    /// Returns `true` if the target is the assistant.
    #[must_use]
    pub const fn is_assistant(&self) -> bool {
        matches!(self, Self::Assistant(_))
    }
}

impl Serialize for QuestionTarget {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::User => serializer.serialize_str("user"),
            Self::Assistant(config) if config.is_empty() => serializer.serialize_str("assistant"),
            Self::Assistant(config) => config.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for QuestionTarget {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct QuestionTargetVisitor;

        impl<'de> serde::de::Visitor<'de> for QuestionTargetVisitor {
            type Value = QuestionTarget;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter
                    .write_str("\"user\", \"assistant\", or a map of assistant config overrides")
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<QuestionTarget, E> {
                match v {
                    "user" => Ok(QuestionTarget::User),
                    "assistant" => Ok(QuestionTarget::Assistant(Box::default())),
                    _ => Err(serde::de::Error::unknown_variant(v, &["user", "assistant"])),
                }
            }

            fn visit_map<A>(self, map: A) -> Result<QuestionTarget, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let config = PartialAssistantConfig::deserialize(
                    serde::de::value::MapAccessDeserializer::new(map),
                )?;
                Ok(QuestionTarget::Assistant(Box::new(config)))
            }
        }

        deserializer.deserialize_any(QuestionTargetVisitor)
    }
}

impl schematic::Schematic for QuestionTarget {
    fn schema_name() -> Option<String> {
        Some("QuestionTarget".to_owned())
    }

    fn build_schema(mut schema: schematic::SchemaBuilder) -> schematic::Schema {
        use schematic::schema::{EnumType, LiteralValue, UnionType};

        schema.union(UnionType::new_any([
            schema.nest().enumerable(EnumType::new([
                LiteralValue::String("user".into()),
                LiteralValue::String("assistant".into()),
            ])),
            schema.infer::<PartialAssistantConfig>(),
        ]))
    }
}

/// CLI directive scope: which kind of `--tool` / `--no-tool` directive is being
/// matched against a tool's [`AllowToggle`] policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToggleScope {
    /// `-t` / `-T` with no argument: a bulk directive over all tools.
    Bulk,

    /// `-t NAME` / `-T NAME`: a directive naming a single tool.
    Named,

    /// `-t GROUP` / `-T GROUP`: a directive naming a tool group.
    ///
    /// Reserved for tool-group parsing; no directive parser produces this value
    /// yet.
    NamedGroup,
}

/// Which CLI directives may flip a tool's enabled state.
///
/// - `any`: any `--tool` / `--no-tool` directive may flip the state (default).
/// - `never`: no directive may flip the state (the tool is locked).
/// - `if_named`: only a directive that names the tool may flip the state.
/// - `if_named_or_group`: a directive naming the tool or its group may flip the
///   state.
///   Behaves like `if_named` until tool groups land.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ConfigEnum)]
#[serde(rename_all = "snake_case")]
pub enum AllowToggle {
    /// Any directive may flip the tool's state.
    #[default]
    #[serde(rename = "any")]
    Always,

    /// No directive may flip the tool's state.
    Never,

    /// Only named-tool directives may flip the tool's state.
    IfNamed,

    /// Named-tool or named-group directives may flip the tool's state.
    IfNamedOrGroup,
}

/// Resolved tool activation: the effective enabled `state` and the
/// `allow_toggle` policy that governs which CLI directives may change it.
///
/// Produced on demand by the effective-enable resolver
/// ([`ToolConfigWithDefaults::effective_enable`] and
/// [`PartialEnableConfig::effective`]); never stored directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Enable {
    /// Whether the tool is enabled.
    pub state: bool,

    /// Which directive scopes may flip [`state`].
    ///
    /// [`state`]: Self::state
    pub allow_toggle: AllowToggle,
}

impl Enable {
    /// Returns whether the tool is enabled.
    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        self.state
    }

    /// Returns whether the tool's state is locked, i.e. no directive may flip
    /// it.
    #[must_use]
    pub const fn is_locked(&self) -> bool {
        matches!(self.allow_toggle, AllowToggle::Never)
    }

    /// Returns whether a directive of the given [`ToggleScope`] may flip the
    /// tool's state under the current [`AllowToggle`] policy.
    ///
    /// `Always` accepts every scope, `Never` accepts none, `IfNamed` accepts
    /// only named-tool directives, and `IfNamedOrGroup` accepts named-tool and
    /// named-group directives.
    #[must_use]
    pub const fn accepts(&self, scope: ToggleScope) -> bool {
        matches!(
            (self.allow_toggle, scope),
            (AllowToggle::Always, _)
                | (AllowToggle::IfNamed, ToggleScope::Named)
                | (
                    AllowToggle::IfNamedOrGroup,
                    ToggleScope::Named | ToggleScope::NamedGroup
                )
        )
    }
}

/// Tool activation: whether the tool is enabled and which `--tool` /
/// `--no-tool` CLI directives may change that.
///
/// ```toml
/// # Bool shorthand: enabled / disabled, freely toggleable.
/// enable = true
///
/// # Table form for finer control. An omitted field inherits from the global
/// # `[conversation.tools.'*']` defaults, then falls back to enabled / `any`.
/// enable = { state = false, allow_toggle = "if_named" }  # off unless named
/// enable = { state = true, allow_toggle = "never" }      # always on, locked
/// ```
///
/// The legacy strings `"on"`, `"off"`, `"always"` (= locked-on), and
/// `"explicit"` (= off-unless-named) are still accepted on input.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(
    rename_all = "snake_case",
    no_deserialize_derive,
    schema_union_with = enable_input_shapes
)]
pub struct EnableConfig {
    /// Whether the tool is enabled.
    ///
    /// When unset, inherits from the `[conversation.tools.'*']` defaults, then
    /// falls back to enabled.
    pub state: Option<bool>,

    /// Which `--tool` / `--no-tool` directives may flip `state`.
    ///
    /// - `any`: any directive may flip it (the default).
    /// - `never`: no directive may flip it (the tool is locked).
    /// - `if_named`: only a directive that names the tool may flip it.
    /// - `if_named_or_group`: a directive naming the tool or its group may flip
    ///   it.
    ///
    /// When unset, inherits from the `[conversation.tools.'*']` defaults, then
    /// falls back to `any`.
    pub allow_toggle: Option<AllowToggle>,
}

impl PartialEnableConfig {
    /// Enabled, freely toggleable.
    pub const ON: Self = Self {
        state: Some(true),
        allow_toggle: Some(AllowToggle::Always),
    };

    /// Disabled, freely toggleable.
    pub const OFF: Self = Self {
        state: Some(false),
        allow_toggle: Some(AllowToggle::Always),
    };

    /// Enabled, cannot be toggled off.
    pub const LOCKED_ON: Self = Self {
        state: Some(true),
        allow_toggle: Some(AllowToggle::Never),
    };

    /// Disabled, cannot be toggled on.
    pub const LOCKED_OFF: Self = Self {
        state: Some(false),
        allow_toggle: Some(AllowToggle::Never),
    };

    /// Resolve this per-tool value against a `defaults` layer into the
    /// effective [`Enable`].
    ///
    /// Each field is filled from `self`, then `defaults`, then the hardcoded
    /// fallback (`state = true`, `allow_toggle = any`).
    #[must_use]
    pub fn effective(&self, defaults: &Self) -> Enable {
        Enable {
            state: self.state.or(defaults.state).unwrap_or(true),
            allow_toggle: self
                .allow_toggle
                .or(defaults.allow_toggle)
                .unwrap_or_default(),
        }
    }
}

/// The non-table shapes `enable` accepts, for the schema.
///
/// The table form is described by the derived struct schema; these are the
/// shorthands its hand-written `Deserialize` also accepts, which the derive
/// cannot see.
fn enable_input_shapes(schema: &schematic::SchemaBuilder) -> Vec<schematic::Schema> {
    use schematic::schema::{BooleanType, EnumType, LiteralValue};

    vec![
        schema.nest().boolean(BooleanType::default()),
        schema.nest().enumerable(EnumType::new([
            LiteralValue::String("on".into()),
            LiteralValue::String("off".into()),
            LiteralValue::String("always".into()),
            LiteralValue::String("explicit".into()),
        ])),
    ]
}

impl From<bool> for PartialEnableConfig {
    fn from(state: bool) -> Self {
        Self {
            state: Some(state),
            allow_toggle: Some(AllowToggle::Always),
        }
    }
}

impl FromStr for PartialEnableConfig {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "true" | "on" => Self::ON,
            "false" | "off" => Self::OFF,
            "always" => Self::LOCKED_ON,
            "explicit" => Self {
                state: Some(false),
                allow_toggle: Some(AllowToggle::IfNamed),
            },
            _ => {
                return Err(format!(
                    "invalid enable value: '{s}', expected a boolean, one of \"on\", \"off\", \
                     \"explicit\", \"always\", or a {{ state, allow_toggle }} table"
                ));
            }
        })
    }
}

impl AssignKeyValue for PartialEnableConfig {
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => *self = kv.try_object_bool_or_from_str(unknown)?,
            "state" => self.state = kv.try_some_bool()?,
            "allow_toggle" => self.allow_toggle = kv.try_some_from_str()?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialEnableConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            state: delta_opt(self.state.as_ref(), next.state),
            allow_toggle: delta_opt(self.allow_toggle.as_ref(), next.allow_toggle),
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        Self {
            state: delta_opt_at(
                &path(prefix, "state"),
                self.state.as_ref(),
                next.state,
                unsets,
            ),
            allow_toggle: delta_opt_at(
                &path(prefix, "allow_toggle"),
                self.allow_toggle.as_ref(),
                next.allow_toggle,
                unsets,
            ),
        }
    }
}

impl ToPartial for EnableConfig {
    fn to_partial(&self) -> Self::Partial {
        PartialEnableConfig {
            state: self.state,
            allow_toggle: self.allow_toggle,
        }
    }
}

/// What happens to the operations after one of them fails.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ConfigEnum)]
#[serde(rename_all = "snake_case")]
pub enum FanOutOnError {
    /// Run every operation, whatever the others do.
    ///
    /// Each failure is reported in its own section of the folded result.
    #[default]
    Continue,

    /// Start no further operations once one has failed.
    ///
    /// Operations already in flight run to completion; nothing is aborted.
    /// The folded result names the operations that never started.
    Stop,
}

/// Resolved fan-out policy for a tool: how many operations may run at once and
/// what happens after one fails.
///
/// Produced on demand by [`ToolConfigWithDefaults::fan_out`]; never stored
/// directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FanOut {
    /// Maximum operations in flight at once.
    ///
    /// `None` is unbounded.
    pub concurrency: Option<usize>,

    /// What happens to the remaining operations after one fails.
    pub on_error: FanOutOnError,
}

impl FanOut {
    /// Returns whether operations run strictly one at a time, in the order the
    /// assistant wrote them.
    #[must_use]
    pub const fn is_sequential(&self) -> bool {
        matches!(self.concurrency, Some(1))
    }

    /// Returns whether a failure stops the operations that have not started.
    #[must_use]
    pub const fn stops_on_error(&self) -> bool {
        matches!(self.on_error, FanOutOnError::Stop)
    }
}

/// Whether a single tool call may carry several independent operations, and how
/// they run.
///
/// A tool with fan-out enabled takes an `ops` array whose elements each hold
/// one complete set of the tool's own arguments.
/// JP runs them as if the assistant had issued separate calls, and folds the
/// results back into one response.
/// The tool itself is unchanged: it still receives one operation's arguments
/// per invocation.
///
/// ```toml
/// # Bool shorthand: enabled, unbounded, every failure reported.
/// fan_out = true
///
/// # Table form. Omitted fields fall back to unbounded and `continue`.
/// fan_out = { concurrency = 1, on_error = "stop" }  # ordered writes
/// fan_out = { concurrency = 4 }                     # rate-limited endpoint
/// ```
///
/// Omit the key entirely to leave the tool's schema untouched.
/// Tools that already accept several targets in one call (`fs_modify_file`,
/// `bash`) are a different shape and should not set this.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(
    rename_all = "snake_case",
    no_deserialize_derive,
    schema_union_with = fan_out_input_shapes
)]
pub struct FanOutConfig {
    /// Whether the tool accepts several operations in one call.
    ///
    /// Defaults to `true` when the table form is used, so naming any other
    /// field turns fan-out on.
    pub enabled: Option<bool>,

    /// Maximum operations in flight at once.
    ///
    /// Defaults to unbounded; `0` also means unbounded.
    /// Set to `1` to run them one at a time, in the order the assistant wrote
    /// them, which is what an ordered sequence of writes needs.
    /// Set to a small number for an endpoint that rate-limits.
    pub concurrency: Option<usize>,

    /// What happens to the remaining operations after one fails.
    ///
    /// - `continue` (the default): every operation runs, and each failure is
    ///   reported in its own section of the result.
    /// - `stop`: no further operation is started.
    ///   Operations already running finish; nothing is aborted.
    ///   The result names the ones that never ran.
    pub on_error: Option<FanOutOnError>,
}

impl PartialFanOutConfig {
    /// Fan-out on, unbounded, reporting every failure.
    pub const ON: Self = Self {
        enabled: Some(true),
        concurrency: None,
        on_error: None,
    };

    /// Fan-out off.
    pub const OFF: Self = Self {
        enabled: Some(false),
        concurrency: None,
        on_error: None,
    };

    /// Resolve into the effective [`FanOut`], or `None` when fan-out is off.
    ///
    /// A `concurrency` of `0` is read as unbounded rather than as "never run
    /// anything": a tool that accepts operations and then runs none of them is
    /// not a state any configuration should be able to express by accident.
    #[must_use]
    pub fn effective(&self) -> Option<FanOut> {
        if !self.enabled.unwrap_or(true) {
            return None;
        }

        Some(FanOut {
            concurrency: self.concurrency.filter(|v| *v > 0),
            on_error: self.on_error.unwrap_or_default(),
        })
    }
}

/// The non-table shapes `fan_out` accepts, for the schema.
///
/// The table form is described by the derived struct schema; the bool shorthand
/// is what its hand-written `Deserialize` also accepts, which the derive cannot
/// see.
fn fan_out_input_shapes(schema: &schematic::SchemaBuilder) -> Vec<schematic::Schema> {
    use schematic::schema::BooleanType;

    vec![schema.nest().boolean(BooleanType::default())]
}

impl From<bool> for PartialFanOutConfig {
    fn from(enabled: bool) -> Self {
        Self {
            enabled: Some(enabled),
            concurrency: None,
            on_error: None,
        }
    }
}

impl FromStr for PartialFanOutConfig {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "true" | "on" => Self::ON,
            "false" | "off" => Self::OFF,
            _ => {
                return Err(format!(
                    "invalid fan_out value: '{s}', expected a boolean or a {{ enabled, \
                     concurrency, on_error }} table"
                ));
            }
        })
    }
}

impl AssignKeyValue for PartialFanOutConfig {
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => *self = kv.try_object_bool_or_from_str(unknown)?,
            "enabled" => self.enabled = kv.try_some_bool()?,
            "concurrency" => self.concurrency = kv.try_some_number_or_from_str()?,
            "on_error" => self.on_error = kv.try_some_from_str()?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialFanOutConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            enabled: delta_opt(self.enabled.as_ref(), next.enabled),
            concurrency: delta_opt(self.concurrency.as_ref(), next.concurrency),
            on_error: delta_opt(self.on_error.as_ref(), next.on_error),
        }
    }
}

impl ToPartial for FanOutConfig {
    fn to_partial(&self) -> Self::Partial {
        PartialFanOutConfig {
            enabled: self.enabled,
            concurrency: self.concurrency,
            on_error: self.on_error,
        }
    }
}

/// Accept a bool or an `{ enabled, concurrency, on_error }` table on input.
/// Output is always the table form (auto-derived), matching how
/// [`PartialEnableConfig`] handles its own shorthand.
impl<'de> Deserialize<'de> for PartialFanOutConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct FanOutVisitor;

        impl<'de> serde::de::Visitor<'de> for FanOutVisitor {
            type Value = PartialFanOutConfig;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a boolean or an { enabled, concurrency, on_error } table")
            }

            fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Self::Value, E> {
                Ok(PartialFanOutConfig::from(v))
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                v.parse().map_err(serde::de::Error::custom)
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut enabled: Option<bool> = None;
                let mut concurrency: Option<usize> = None;
                let mut on_error: Option<FanOutOnError> = None;

                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "enabled" => {
                            if enabled.is_some() {
                                return Err(serde::de::Error::duplicate_field("enabled"));
                            }
                            enabled = Some(map.next_value()?);
                        }
                        "concurrency" => {
                            if concurrency.is_some() {
                                return Err(serde::de::Error::duplicate_field("concurrency"));
                            }
                            concurrency = Some(map.next_value()?);
                        }
                        "on_error" => {
                            if on_error.is_some() {
                                return Err(serde::de::Error::duplicate_field("on_error"));
                            }
                            on_error = Some(map.next_value()?);
                        }
                        // Ignored like any other key the config does not
                        // define; the schema walk reports it to the loader.
                        _ => {
                            map.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                }

                Ok(PartialFanOutConfig {
                    enabled,
                    concurrency,
                    on_error,
                })
            }
        }

        deserializer.deserialize_any(FanOutVisitor)
    }
}

/// Accept a bool, a legacy string, or a `{ state, allow_toggle }` table on
/// input.
/// Output is always the table form (auto-derived), mirroring how
/// [`ModelIdConfig`] accepts a `provider/name` string but writes a table.
///
/// [`ModelIdConfig`]: crate::model::id::ModelIdConfig
impl<'de> Deserialize<'de> for PartialEnableConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct EnableVisitor;

        impl<'de> serde::de::Visitor<'de> for EnableVisitor {
            type Value = PartialEnableConfig;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(
                    "a boolean, one of \"on\"/\"off\"/\"explicit\"/\"always\", or a { state, \
                     allow_toggle } table",
                )
            }

            fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Self::Value, E> {
                Ok(PartialEnableConfig::from(v))
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                v.parse().map_err(serde::de::Error::custom)
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut state: Option<bool> = None;
                let mut allow_toggle: Option<AllowToggle> = None;

                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "state" => {
                            if state.is_some() {
                                return Err(serde::de::Error::duplicate_field("state"));
                            }
                            state = Some(map.next_value()?);
                        }
                        "allow_toggle" => {
                            if allow_toggle.is_some() {
                                return Err(serde::de::Error::duplicate_field("allow_toggle"));
                            }
                            allow_toggle = Some(map.next_value()?);
                        }
                        // Ignored like any other key the config does not
                        // define; the schema walk reports it to the loader.
                        _ => {
                            map.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                }

                Ok(PartialEnableConfig {
                    state,
                    allow_toggle,
                })
            }
        }

        deserializer.deserialize_any(EnableVisitor)
    }
}

#[cfg(test)]
#[path = "tool_tests.rs"]
mod tests;
