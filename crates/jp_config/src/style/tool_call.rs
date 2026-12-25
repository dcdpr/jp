//! Tool call styling configuration.

use schematic::Config;

use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, missing_key},
    delta::{PartialConfigDelta, delta_opt},
    fill::FillDefaults,
    partial::{ToPartial, partial_opt},
    style::window_rows::WindowRows,
    types::duration::{DurationUnit, deserialize_millis, deserialize_secs, duration_input_shapes},
};

/// Tool call content style configuration.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct ToolCallConfig {
    /// Whether to show the "tool call" text.
    ///
    /// Even if this is disabled, the model can still call tools and receive the
    /// results, but it will not be displayed.
    #[setting(default = true)]
    pub show: bool,

    /// Progress indicator configuration.
    ///
    /// Shows elapsed time for long-running tool executions.
    #[setting(nested)]
    pub progress: ToolProgressConfig,

    /// Preparing indicator configuration.
    ///
    /// Controls the "(receiving arguments… Ns)" suffix shown after the
    /// "Calling tool X" header while arguments are still streaming.
    ///
    /// Note: the "Calling tool X" header itself is always shown immediately
    /// when the tool name is known.
    /// This config only controls the animated suffix that indicates arguments
    /// are still being received.
    #[setting(nested)]
    pub preparing: PreparingConfig,
}

/// Progress indicator configuration for tool execution.
///
/// ```toml
/// [style.tool_call.progress]
/// delay_secs = 3
/// stderr_rows = true
/// ```
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct ToolProgressConfig {
    /// Whether to show the progress indicator.
    ///
    /// Defaults to `true`.
    #[setting(default = true)]
    pub show: bool,

    /// Delay in seconds before showing the progress indicator.
    ///
    /// Defaults to `3`.
    /// Accepts a number of seconds or a duration such as `"30s"` or `"2m"`.
    /// Tools that finish faster than this never show anything.
    /// Set to `0` to show progress immediately.
    #[setting(default = 3, schema_union_with = duration_input_shapes)]
    #[serde(deserialize_with = "deserialize_secs")]
    pub delay_secs: u32,

    /// Interval in milliseconds between progress updates.
    ///
    /// Defaults to `100`.
    /// Accepts a number of milliseconds or a duration such as `"250ms"` or
    /// `"1s"`.
    #[setting(default = 100, schema_union_with = duration_input_shapes)]
    #[serde(deserialize_with = "deserialize_millis")]
    pub interval_ms: u32,

    /// Rows of tool stderr to show above the timer.
    ///
    /// - `false` or `0`: show the timer alone.
    /// - `true`: size the window from the terminal height.
    ///   This is the default.
    /// - `N`: show exactly `N` rows.
    ///
    /// A tool that outlives `delay_secs` — a build, a test run, a deploy — is
    /// the one whose output you want, and `delay_secs` is what keeps quick
    /// tools from showing anything at all.
    /// The lines are erased with the timer and never reach the transcript; the
    /// tool's full output still goes to the assistant either way.
    ///
    /// This is the size of the window, which is screen space and therefore
    /// shared: one window holds every tool running at once, each line labelled
    /// with the tool that wrote it.
    /// To keep one noisy tool out of it, set
    /// `conversation.tools.<name>.style.print_stderr = false` rather than
    /// shrinking the window for everything.
    #[setting(default = "auto")]
    pub stderr_rows: WindowRows,

    /// Whether to leave a line saying how long the tools ran once they finish.
    ///
    /// Defaults to `false`, which erases the progress indicator without a
    /// trace.
    /// When `true`, the indicator is replaced by a line such as `⏱ Ran for
    /// 7.8s` once the last tool started with it returns, above that tool's
    /// result.
    ///
    /// Tools the assistant calls together share one indicator, so the line
    /// gives the time they ran for together, including any question a running
    /// tool asked.
    /// The line is left only when the indicator was due to show: on a terminal,
    /// with `show` enabled, once `delay_secs` have passed.
    /// Tools that finish sooner leave nothing behind, and neither do tools that
    /// are interrupted.
    /// The time is shown in the terminal only; the assistant does not receive
    /// it.
    #[setting(default = false)]
    pub keep: bool,
}

/// Configuration for the "(receiving arguments…)" indicator shown while tool
/// call arguments are still streaming from the LLM.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct PreparingConfig {
    /// Whether to show the "(receiving arguments…)" suffix.
    ///
    /// When disabled, only the "Calling tool X" header is shown immediately,
    /// with no animated suffix while arguments stream.
    #[setting(default = true)]
    pub show: bool,

    /// Delay in seconds before appending the "(receiving arguments…)" suffix.
    ///
    /// Accepts a number of seconds or a duration such as `"30s"` or `"2m"`.
    ///
    /// The "Calling tool X" header is always shown immediately.
    /// This delay controls when the animated "(receiving arguments… Ns)"
    /// suffix appears.
    /// Set to 0 to show the suffix immediately.
    #[setting(default = 3, schema_union_with = duration_input_shapes)]
    #[serde(deserialize_with = "deserialize_secs")]
    pub delay_secs: u32,

    /// Interval in milliseconds between timer updates in the suffix.
    ///
    /// Accepts a number of milliseconds or a duration such as `"250ms"` or
    /// `"1s"`.
    #[setting(default = 100, schema_union_with = duration_input_shapes)]
    #[serde(deserialize_with = "deserialize_millis")]
    pub interval_ms: u32,
}

impl AssignKeyValue for PartialToolCallConfig {
    fn assign(&mut self, mut kv: KvAssignment) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self)?,
            "show" => self.show = kv.try_some_bool()?,
            _ if kv.p("progress") => self.progress.assign(kv)?,
            _ if kv.p("preparing") => self.preparing.assign(kv)?,
            _ => return missing_key(&kv),
        }

        Ok(())
    }
}

impl AssignKeyValue for PartialToolProgressConfig {
    fn assign(&mut self, kv: KvAssignment) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self)?,
            "show" => self.show = kv.try_some_bool()?,
            "delay_secs" => self.delay_secs = kv.try_some_duration(DurationUnit::Seconds)?,
            "interval_ms" => self.interval_ms = kv.try_some_duration(DurationUnit::Milliseconds)?,
            "stderr_rows" => self.stderr_rows = kv.try_some_bool_number_or_from_str()?,
            "keep" => self.keep = kv.try_some_bool()?,
            _ => return missing_key(&kv),
        }

        Ok(())
    }
}

impl AssignKeyValue for PartialPreparingConfig {
    fn assign(&mut self, kv: KvAssignment) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self)?,
            "show" => self.show = kv.try_some_bool()?,
            "delay_secs" => self.delay_secs = kv.try_some_duration(DurationUnit::Seconds)?,
            "interval_ms" => self.interval_ms = kv.try_some_duration(DurationUnit::Milliseconds)?,
            _ => return missing_key(&kv),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialToolCallConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            show: delta_opt(self.show.as_ref(), next.show),
            progress: self.progress.delta(next.progress),
            preparing: self.preparing.delta(next.preparing),
        }
    }
}

impl PartialConfigDelta for PartialToolProgressConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            show: delta_opt(self.show.as_ref(), next.show),
            delay_secs: delta_opt(self.delay_secs.as_ref(), next.delay_secs),
            interval_ms: delta_opt(self.interval_ms.as_ref(), next.interval_ms),
            stderr_rows: delta_opt(self.stderr_rows.as_ref(), next.stderr_rows),
            keep: delta_opt(self.keep.as_ref(), next.keep),
        }
    }
}

impl PartialConfigDelta for PartialPreparingConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            show: delta_opt(self.show.as_ref(), next.show),
            delay_secs: delta_opt(self.delay_secs.as_ref(), next.delay_secs),
            interval_ms: delta_opt(self.interval_ms.as_ref(), next.interval_ms),
        }
    }
}

impl FillDefaults for PartialToolCallConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            show: self.show.or(defaults.show),
            progress: self.progress.fill_from(defaults.progress),
            preparing: self.preparing.fill_from(defaults.preparing),
        }
    }
}

impl FillDefaults for PartialToolProgressConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            show: self.show.or(defaults.show),
            delay_secs: self.delay_secs.or(defaults.delay_secs),
            interval_ms: self.interval_ms.or(defaults.interval_ms),
            stderr_rows: self.stderr_rows.or(defaults.stderr_rows),
            keep: self.keep.or(defaults.keep),
        }
    }
}

impl FillDefaults for PartialPreparingConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            show: self.show.or(defaults.show),
            delay_secs: self.delay_secs.or(defaults.delay_secs),
            interval_ms: self.interval_ms.or(defaults.interval_ms),
        }
    }
}

impl ToPartial for ToolCallConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            show: partial_opt(&self.show, defaults.show),
            progress: self.progress.to_partial(),
            preparing: self.preparing.to_partial(),
        }
    }
}

impl ToPartial for ToolProgressConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            show: partial_opt(&self.show, defaults.show),
            delay_secs: partial_opt(&self.delay_secs, defaults.delay_secs),
            interval_ms: partial_opt(&self.interval_ms, defaults.interval_ms),
            stderr_rows: partial_opt(&self.stderr_rows, defaults.stderr_rows),
            keep: partial_opt(&self.keep, defaults.keep),
        }
    }
}

impl ToPartial for PreparingConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            show: partial_opt(&self.show, defaults.show),
            delay_secs: partial_opt(&self.delay_secs, defaults.delay_secs),
            interval_ms: partial_opt(&self.interval_ms, defaults.interval_ms),
        }
    }
}
