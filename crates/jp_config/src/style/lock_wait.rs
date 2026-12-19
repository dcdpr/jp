//! Lock-wait progress indicator configuration.

use schematic::Config;

use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, UnknownKeys, missing_key},
    delta::{PartialConfigDelta, delta_opt},
    fill::FillDefaults,
    partial::{ToPartial, partial_opt},
    types::duration::{DurationUnit, deserialize_millis, deserialize_secs, duration_input_shapes},
};

/// Progress indicator shown while waiting for a conversation lock held by
/// another session.
///
/// When a conversation is locked by another process, the CLI polls for the lock
/// to be released.
/// This configuration controls the timer indicator displayed during that wait.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct LockWaitConfig {
    /// Whether to show the waiting indicator.
    #[setting(default = true)]
    pub show: bool,

    /// Delay in seconds before showing the waiting indicator.
    ///
    /// Accepts a number of seconds or a duration such as `"30s"` or `"2m"`.
    ///
    /// During this initial period, the CLI polls silently.
    /// Set to 0 to show the indicator immediately.
    #[setting(default = 1, schema_union_with = duration_input_shapes)]
    #[serde(deserialize_with = "deserialize_secs")]
    pub delay_secs: u32,

    /// Interval in milliseconds between timer updates.
    ///
    /// Accepts a number of milliseconds or a duration such as `"250ms"` or
    /// `"1s"`.
    #[setting(default = 100, schema_union_with = duration_input_shapes)]
    #[serde(deserialize_with = "deserialize_millis")]
    pub interval_ms: u32,

    /// Timeout in seconds before showing the interactive prompt.
    ///
    /// Accepts a number of seconds or a duration such as `"30s"` or `"2m"`.
    ///
    /// After this period, the CLI stops polling silently and asks the user
    /// whether to continue waiting, start a new conversation, or cancel.
    #[setting(default = 10, schema_union_with = duration_input_shapes)]
    #[serde(deserialize_with = "deserialize_secs")]
    pub timeout_secs: u32,
}

impl AssignKeyValue for PartialLockWaitConfig {
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            "show" => self.show = kv.try_some_bool()?,
            "delay_secs" => self.delay_secs = kv.try_some_duration(DurationUnit::Seconds)?,
            "interval_ms" => self.interval_ms = kv.try_some_duration(DurationUnit::Milliseconds)?,
            "timeout_secs" => self.timeout_secs = kv.try_some_duration(DurationUnit::Seconds)?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialLockWaitConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            show: delta_opt(self.show.as_ref(), next.show),
            delay_secs: delta_opt(self.delay_secs.as_ref(), next.delay_secs),
            interval_ms: delta_opt(self.interval_ms.as_ref(), next.interval_ms),
            timeout_secs: delta_opt(self.timeout_secs.as_ref(), next.timeout_secs),
        }
    }
}

impl Default for LockWaitConfig {
    fn default() -> Self {
        Self {
            show: true,
            delay_secs: 1,
            interval_ms: 100,
            timeout_secs: 10,
        }
    }
}

impl FillDefaults for PartialLockWaitConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            show: self.show.or(defaults.show),
            delay_secs: self.delay_secs.or(defaults.delay_secs),
            interval_ms: self.interval_ms.or(defaults.interval_ms),
            timeout_secs: self.timeout_secs.or(defaults.timeout_secs),
        }
    }
}

impl ToPartial for LockWaitConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            show: partial_opt(&self.show, defaults.show),
            delay_secs: partial_opt(&self.delay_secs, defaults.delay_secs),
            interval_ms: partial_opt(&self.interval_ms, defaults.interval_ms),
            timeout_secs: partial_opt(&self.timeout_secs, defaults.timeout_secs),
        }
    }
}
