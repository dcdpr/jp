//! MCP server progress indicator configuration.

use schematic::Config;

use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, UnknownKeys, missing_key},
    delta::{PartialConfigDelta, delta_opt},
    fill::FillDefaults,
    partial::{ToPartial, partial_opt},
    style::window_rows::WindowRows,
    types::duration::{DurationUnit, deserialize_millis, deserialize_secs, duration_input_shapes},
};

/// Progress indicator shown while MCP servers start and list their tools.
///
/// Enabled MCP servers boot in the background when a query starts.
/// When one or more of them are still starting by the time the query needs
/// them, or are slow to list their tools, the CLI waits and shows a timer
/// listing the pending servers.
///
/// ```toml
/// [style.mcp_startup]
/// delay_secs = 4
/// stderr_rows = true
/// ```
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct McpStartupConfig {
    /// Whether to show the startup indicator.
    ///
    /// Defaults to `true`.
    #[setting(default = true)]
    pub show: bool,

    /// Delay in seconds before showing the startup indicator.
    ///
    /// Defaults to `4`.
    /// Accepts a number of seconds or a duration such as `"30s"` or `"2m"`.
    /// Servers that finish starting and listing their tools within this period
    /// never trigger the indicator.
    /// Set to 0 to show the indicator immediately.
    #[setting(default = 4, schema_union_with = duration_input_shapes)]
    #[serde(deserialize_with = "deserialize_secs")]
    pub delay_secs: u32,

    /// Interval in milliseconds between timer updates.
    ///
    /// Defaults to `100`.
    /// Accepts a number of milliseconds or a duration such as `"250ms"` or
    /// `"1s"`.
    #[setting(default = 100, schema_union_with = duration_input_shapes)]
    #[serde(deserialize_with = "deserialize_millis")]
    pub interval_ms: u32,

    /// Rows of the starting servers' stderr to show above the timer.
    ///
    /// - `false` or `0`: show the timer alone.
    /// - `true`: size the window from the terminal height.
    ///   This is the default.
    /// - `N`: show exactly `N` rows.
    ///
    /// A server that builds from source on first launch can take minutes, and a
    /// bare climbing number cannot be told apart from a hang; the compiler's
    /// own progress can.
    /// The lines are erased with the timer and never reach the transcript.
    ///
    /// One window is shared by every server starting at once, each line
    /// labelled with the server that wrote it.
    ///
    /// Set to `false` if a startup wrapper echoes anything you would rather not
    /// have on screen during a screen share — a resolved token, say.
    /// The rows are the child's own output and nothing inspects them for
    /// secrets.
    #[setting(default = "auto")]
    pub stderr_rows: WindowRows,
}

impl AssignKeyValue for PartialMcpStartupConfig {
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            "show" => self.show = kv.try_some_bool()?,
            "delay_secs" => self.delay_secs = kv.try_some_duration(DurationUnit::Seconds)?,
            "interval_ms" => self.interval_ms = kv.try_some_duration(DurationUnit::Milliseconds)?,
            "stderr_rows" => self.stderr_rows = kv.try_some_bool_number_or_from_str()?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialMcpStartupConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            show: delta_opt(self.show.as_ref(), next.show),
            delay_secs: delta_opt(self.delay_secs.as_ref(), next.delay_secs),
            interval_ms: delta_opt(self.interval_ms.as_ref(), next.interval_ms),
            stderr_rows: delta_opt(self.stderr_rows.as_ref(), next.stderr_rows),
        }
    }
}

impl FillDefaults for PartialMcpStartupConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            show: self.show.or(defaults.show),
            delay_secs: self.delay_secs.or(defaults.delay_secs),
            interval_ms: self.interval_ms.or(defaults.interval_ms),
            stderr_rows: self.stderr_rows.or(defaults.stderr_rows),
        }
    }
}

impl ToPartial for McpStartupConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            show: partial_opt(&self.show, defaults.show),
            delay_secs: partial_opt(&self.delay_secs, defaults.delay_secs),
            interval_ms: partial_opt(&self.interval_ms, defaults.interval_ms),
            stderr_rows: partial_opt(&self.stderr_rows, defaults.stderr_rows),
        }
    }
}

#[cfg(test)]
#[path = "mcp_startup_tests.rs"]
mod tests;
