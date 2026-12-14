//! MCP provider configurations.

use std::path::PathBuf;

use schematic::{Config, ConfigEnum};
use serde::{Deserialize, Serialize};

use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, UnknownKeys, missing_key},
    delta::{
        PartialConfigDelta, delta_opt, delta_opt_mergeable_vec, delta_opt_partial,
        delta_opt_partial_at, path,
    },
    internal::merge::ordered_vec_with_strategy,
    partial::{ToPartial, partial_opt, partial_opt_config},
    types::vec::MergeableVec,
};

/// MCP provider configuration.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case", serde(tag = "type"))]
pub enum McpProviderConfig {
    /// Standard input/output transport.
    #[setting(nested)]
    Stdio(StdioConfig),
}

impl AssignKeyValue for PartialMcpProviderConfig {
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match self {
            Self::Stdio(config) => config.assign(kv, unknown),
        }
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
        }
    }
}

impl ToPartial for McpProviderConfig {
    fn to_partial(&self) -> Self::Partial {
        match self {
            Self::Stdio(config) => Self::Partial::Stdio(config.to_partial()),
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
    /// Appends to the list from any earlier layer.
    /// Set a strategy to override that:
    ///
    /// ```toml
    /// arguments = { value = ["serve"], strategy = "replace" }
    /// ```
    #[setting(
        default,
        partial_via = MergeableVec::<String>,
        merge = ordered_vec_with_strategy,
    )]
    pub arguments: Vec<String>,

    /// The environment variables to expose to the command.
    ///
    /// By default, the command inherits the environment of the parent process.
    /// You can use this to add additional environment variables, or override
    /// existing ones.
    ///
    /// Appends to the list from any earlier layer, and accepts a `strategy` the
    /// same way `arguments` does.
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
    /// The window covers everything from spawning the command to the server
    /// answering the MCP `initialize` request.
    /// Increase it for servers that do expensive work on startup, such as
    /// compiling from source.
    /// Set to 0 to wait indefinitely (no timeout).
    #[setting(default = 60)]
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
                    ordered_vec_with_strategy,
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
            "startup_timeout_secs" => self.startup_timeout_secs = kv.try_some_u32()?,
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
