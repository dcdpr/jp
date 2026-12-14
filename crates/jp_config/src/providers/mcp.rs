//! MCP provider configurations.

use std::path::PathBuf;

use schematic::{Config, ConfigEnum};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    assignment::{
        AssignKeyValue, AssignResult, KvAssignment, KvValue, UnknownKeys, assignment_error,
        missing_key, type_error,
    },
    delta::{
        PartialConfigDelta, delta_opt, delta_opt_at, delta_opt_mergeable_vec, delta_opt_partial,
        delta_opt_partial_at, path,
    },
    internal::merge::{ordered_vec_with_strategy, replacing_vec_with_strategy},
    partial::{ToPartial, partial_opt, partial_opt_config, partial_opts},
    types::{
        duration::{DurationUnit, deserialize_secs, duration_input_shapes},
        vec::MergeableVec,
    },
};

/// MCP provider configuration.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case", serde(tag = "type"))]
pub enum McpProviderConfig {
    /// Standard input/output transport.
    #[setting(default, nested)]
    Stdio(StdioConfig),

    /// Streamable HTTP transport.
    #[setting(nested)]
    Http(HttpConfig),
}

impl AssignKeyValue for PartialMcpProviderConfig {
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        // `type` belongs to the entry, not to either transport's fields, so it
        // is read here before the rest reaches the variant.
        match kv.key_string().as_str() {
            "type" => {
                let kind = kv.clone().try_string()?;
                return self.select(&kind).or_else(|error| {
                    assignment_error(&kv.key, Value::String(kind), error.into()).map_err(Into::into)
                });
            }
            "" => {
                if let KvValue::Json(Value::Object(object)) = &mut kv.value
                    && let Some(kind) = object.remove("type")
                {
                    let Value::String(name) = &kind else {
                        return type_error(&kv.key, &KvValue::Json(kind), &["string"])
                            .map_err(Into::into);
                    };
                    if let Err(error) = self.select(name) {
                        return assignment_error(&kv.key, kind.clone(), error.into())
                            .map_err(Into::into);
                    }
                }
            }
            _ => {}
        }

        match self {
            Self::Stdio(config) => config.assign(kv, unknown),
            Self::Http(config) => config.assign(kv, unknown),
        }
    }
}

impl PartialMcpProviderConfig {
    /// Switch the entry to the transport `kind` names.
    ///
    /// Naming the transport the entry already uses keeps its fields.
    /// Naming the other one starts that transport from its defaults, since the
    /// two share no fields worth carrying over.
    fn select(&mut self, kind: &str) -> Result<(), String> {
        match (kind, &*self) {
            ("stdio", Self::Stdio(_)) | ("http", Self::Http(_)) => {}
            ("stdio", _) => *self = Self::Stdio(PartialStdioConfig::default()),
            ("http", _) => *self = Self::Http(PartialHttpConfig::default()),
            (other, _) => {
                return Err(format!(
                    "unknown MCP server type `{other}`, must be one of: stdio, http"
                ));
            }
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialMcpProviderConfig {
    fn delta(&self, next: Self) -> Self {
        match (self, next) {
            (Self::Stdio(prev), Self::Stdio(next)) => Self::Stdio(PartialStdioConfig {
                command: delta_opt(prev.command.as_ref(), next.command),
                arguments: delta_opt_mergeable_vec(prev.arguments.as_ref(), next.arguments),
                variables: delta_opt_mergeable_vec(prev.variables.as_ref(), next.variables),
                checksum: delta_opt_partial(prev.checksum.as_ref(), next.checksum),
                optional: delta_opt(prev.optional.as_ref(), next.optional),
                startup_timeout_secs: delta_opt(
                    prev.startup_timeout_secs.as_ref(),
                    next.startup_timeout_secs,
                ),
            }),
            (Self::Http(prev), Self::Http(next)) => Self::Http(prev.delta(next)),
            // Merging a different transport replaces the entry whole.
            (_, next) => next,
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        match (self, next) {
            (Self::Stdio(prev), Self::Stdio(next)) => Self::Stdio(PartialStdioConfig {
                command: delta_opt(prev.command.as_ref(), next.command),
                // `arguments` and `variables` state `replace` themselves, so a
                // dropped element travels in the value.
                arguments: delta_opt_mergeable_vec(prev.arguments.as_ref(), next.arguments),
                variables: delta_opt_mergeable_vec(prev.variables.as_ref(), next.variables),
                checksum: delta_opt_partial_at(
                    &path(prefix, "checksum"),
                    prev.checksum.as_ref(),
                    next.checksum,
                    unsets,
                ),
                optional: delta_opt(prev.optional.as_ref(), next.optional),
                startup_timeout_secs: delta_opt(
                    prev.startup_timeout_secs.as_ref(),
                    next.startup_timeout_secs,
                ),
            }),
            (Self::Http(prev), Self::Http(next)) => {
                Self::Http(prev.delta_with_unsets(next, prefix, unsets))
            }
            (_, next) => next,
        }
    }
}

impl McpProviderConfig {
    /// Whether a failed start of this server should be tolerated.
    ///
    /// Optional servers are logged at `warn` and skipped; tools backed by them
    /// are filtered out of the resolved tool list before the LLM ever sees
    /// them.
    /// Required servers (the default) abort the command on any startup failure.
    #[must_use]
    pub const fn optional(&self) -> bool {
        match self {
            Self::Stdio(config) => config.optional,
            Self::Http(config) => config.optional,
        }
    }

    /// Seconds the server has to complete the handshake, and to list its tools.
    ///
    /// `0` means no limit.
    #[must_use]
    pub const fn startup_timeout_secs(&self) -> u32 {
        match self {
            Self::Stdio(config) => config.startup_timeout_secs,
            Self::Http(config) => config.startup_timeout_secs,
        }
    }
}

impl ToPartial for McpProviderConfig {
    fn to_partial(&self) -> Self::Partial {
        match self {
            Self::Stdio(config) => Self::Partial::Stdio(config.to_partial()),
            Self::Http(config) => Self::Partial::Http(config.to_partial()),
        }
    }
}

/// Standard input/output transport.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case", schema_deny_unknown_fields)]
pub struct StdioConfig {
    /// The command to run.
    pub command: PathBuf,

    /// The arguments to pass to the command.
    ///
    /// Defaults to `[]`.
    /// A layer that sets `arguments` replaces the list from earlier layers, and
    /// `arguments = []` clears it.
    /// A layer that omits `arguments` keeps the earlier list, so set
    /// `arguments` whenever you change `command`.
    ///
    /// Set `strategy = "append"` or `strategy = "prepend"` to add to the
    /// earlier list instead:
    ///
    /// ```toml
    /// arguments = { value = ["--verbose"], strategy = "append" }
    /// ```
    #[setting(
        default,
        partial_via = MergeableVec::<String>,
        merge = replacing_vec_with_strategy,
    )]
    pub arguments: Vec<String>,

    /// The environment variables to expose to the command.
    ///
    /// By default, the command inherits the environment of the parent process.
    /// You can use this to add additional environment variables, or override
    /// existing ones.
    ///
    /// A layer that sets `variables` appends to the list from earlier layers.
    /// Set `strategy = "replace"` or `strategy = "prepend"` to change that:
    ///
    /// ```toml
    /// variables = { value = ["RUST_LOG=debug"], strategy = "replace" }
    /// ```
    #[setting(
        default,
        partial_via = MergeableVec::<String>,
        merge = ordered_vec_with_strategy,
    )]
    pub variables: Vec<String>,

    /// The binary checksum for the binary.
    #[setting(nested)]
    pub checksum: Option<ChecksumConfig>,

    /// Whether this MCP server is optional.
    ///
    /// When `false` (the default), a startup failure aborts the command — the
    /// same loud failure as before this field existed.
    ///
    /// When `true`, a startup failure is logged at `warn` and the server is
    /// skipped.
    /// Tools that depend on this server are filtered out before they are
    /// presented to the LLM, so the assistant never sees a tool whose backing
    /// server failed to start.
    #[setting(default)]
    pub optional: bool,

    /// Timeout in seconds for the server to start and complete the MCP
    /// handshake.
    ///
    /// Defaults to `60`.
    /// Accepts a number of seconds or a duration such as `"5m"`.
    /// The window covers everything from spawning the command to the server
    /// answering the MCP `initialize` request.
    /// The same limit applies to the server listing its tools.
    /// Increase it for servers that do expensive work on startup, such as
    /// compiling from source.
    /// Set to 0 to wait indefinitely (no timeout).
    #[setting(default = 60, schema_union_with = duration_input_shapes)]
    #[serde(deserialize_with = "deserialize_secs")]
    pub startup_timeout_secs: u32,
}

impl AssignKeyValue for PartialStdioConfig {
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            "command" => self.command = kv.try_some_from_str()?,
            _ if kv.p("arguments") => {
                kv.try_some_mergeable_strings(
                    &mut self.arguments,
                    replacing_vec_with_strategy,
                    unknown,
                )?;
            }
            _ if kv.p("variables") => {
                kv.try_some_mergeable_strings(
                    &mut self.variables,
                    ordered_vec_with_strategy,
                    unknown,
                )?;
            }
            _ if kv.p("checksum") => self.checksum.assign(kv, unknown)?,
            "optional" => self.optional = kv.try_some_bool()?,
            "startup_timeout_secs" => {
                self.startup_timeout_secs = kv.try_some_duration(DurationUnit::Seconds)?;
            }
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl ToPartial for StdioConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        PartialStdioConfig {
            command: partial_opt(&self.command, defaults.command),
            arguments: partial_opt(
                &MergeableVec::from(self.arguments.clone()),
                defaults.arguments,
            ),
            variables: partial_opt(
                &MergeableVec::from(self.variables.clone()),
                defaults.variables,
            ),
            checksum: partial_opt_config(self.checksum.as_ref(), defaults.checksum),
            optional: partial_opt(&self.optional, defaults.optional),
            startup_timeout_secs: partial_opt(
                &self.startup_timeout_secs,
                defaults.startup_timeout_secs,
            ),
        }
    }
}

/// Streamable HTTP transport, for a server reached at a URL.
///
/// ```toml
/// [providers.mcp.moneybird]
/// type = "http"
/// url = "https://moneybird.com/mcp/v1/read_only"
/// bearer_token_env = "MONEYBIRD_MCP_TOKEN"
/// ```
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct HttpConfig {
    /// The URL of the server's MCP endpoint.
    ///
    /// Must use `https`, or `http` for a server on this machine.
    pub url: String,

    /// The environment variable holding a bearer token for the server.
    ///
    /// The token is sent as `Authorization: Bearer <token>` on every request.
    /// The token itself never goes in a config file: conversations store their
    /// config, and this way they store only the variable's name.
    ///
    /// If unset, requests carry no `Authorization` header.
    /// If set and the variable is unset or empty, the server fails to start.
    pub bearer_token_env: Option<String>,

    /// Whether this MCP server is optional.
    ///
    /// When `false` (the default), a failure to connect aborts the command.
    ///
    /// When `true`, a failure to connect is logged at `warn` and the server is
    /// skipped.
    /// Tools that depend on this server are filtered out before they are
    /// presented to the LLM.
    #[setting(default)]
    pub optional: bool,

    /// Timeout in seconds for the server to answer the MCP handshake, and to
    /// list its tools.
    ///
    /// Defaults to `60`.
    /// Accepts a number of seconds or a duration such as `"5m"`.
    /// Set to 0 to wait indefinitely (no timeout).
    #[setting(default = 60, schema_union_with = duration_input_shapes)]
    #[serde(deserialize_with = "deserialize_secs")]
    pub startup_timeout_secs: u32,
}

impl AssignKeyValue for PartialHttpConfig {
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            "url" => self.url = kv.try_some_string()?,
            "bearer_token_env" => self.bearer_token_env = kv.try_some_string()?,
            "optional" => self.optional = kv.try_some_bool()?,
            "startup_timeout_secs" => {
                self.startup_timeout_secs = kv.try_some_duration(DurationUnit::Seconds)?;
            }
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialHttpConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            url: delta_opt(self.url.as_ref(), next.url),
            bearer_token_env: delta_opt(self.bearer_token_env.as_ref(), next.bearer_token_env),
            optional: delta_opt(self.optional.as_ref(), next.optional),
            startup_timeout_secs: delta_opt(
                self.startup_timeout_secs.as_ref(),
                next.startup_timeout_secs,
            ),
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        Self {
            url: delta_opt(self.url.as_ref(), next.url),
            bearer_token_env: delta_opt_at(
                &path(prefix, "bearer_token_env"),
                self.bearer_token_env.as_ref(),
                next.bearer_token_env,
                unsets,
            ),
            optional: delta_opt(self.optional.as_ref(), next.optional),
            startup_timeout_secs: delta_opt(
                self.startup_timeout_secs.as_ref(),
                next.startup_timeout_secs,
            ),
        }
    }
}

impl ToPartial for HttpConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            url: partial_opt(&self.url, defaults.url),
            bearer_token_env: partial_opts(
                self.bearer_token_env.as_ref(),
                defaults.bearer_token_env,
            ),
            optional: partial_opt(&self.optional, defaults.optional),
            startup_timeout_secs: partial_opt(
                &self.startup_timeout_secs,
                defaults.startup_timeout_secs,
            ),
        }
    }
}

/// The checksum for the MCP server binary.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct ChecksumConfig {
    /// The algorithm to use for the checksum.
    #[setting(default)]
    pub algorithm: AlgorithmConfig,

    /// The checksum value.
    pub value: String,
}

impl AssignKeyValue for PartialChecksumConfig {
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            "algorithm" => self.algorithm = kv.try_some_from_str()?,
            "value" => self.value = kv.try_some_string()?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialChecksumConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            algorithm: delta_opt(self.algorithm.as_ref(), next.algorithm),
            value: delta_opt(self.value.as_ref(), next.value),
        }
    }
}

impl ToPartial for ChecksumConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            algorithm: partial_opt(&self.algorithm, defaults.algorithm),
            value: partial_opt(&self.value, defaults.value),
        }
    }
}

/// The algorithm to use for the checksum.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, ConfigEnum)]
pub enum AlgorithmConfig {
    /// SHA-256 checksum.
    #[default]
    #[serde(rename = "sha256")]
    Sha256,

    /// SHA-1 checksum.
    #[serde(rename = "sha1")]
    Sha1,
}

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
