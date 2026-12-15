//! Typewriter effect styling configuration.

use std::{fmt, str::FromStr, time::Duration};

use humantime::{format_duration, parse_duration};
use schematic::{Config, Schema, SchemaBuilder, Schematic};
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, IgnoredAny, MapAccess, Visitor},
};

use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, missing_key},
    delta::{PartialConfigDelta, delta_opt},
    fill::FillDefaults,
    partial::{ToPartial, partial_opt},
};

/// Typewriter style configuration.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct TypewriterConfig {
    /// Delay between printing characters.
    ///
    /// Accepts any [`humantime`]-compatible duration string, e.g. `"3ms"`,
    /// `"500us"`, `"1s"`.
    /// Use `"0s"` to disable.
    ///
    /// The default is `3ms`.
    #[setting(default = "3ms")]
    pub text_delay: DelayDuration,

    /// Delay between printing code-block characters.
    ///
    /// Accepts the same formats as `text_delay`.
    /// The default is `500us`.
    #[setting(default = "500us")]
    pub code_delay: DelayDuration,

    /// Longest output waits behind earlier output before it starts typing.
    ///
    /// Defaults to `200ms`.
    /// Set to `0s` to type everything at `text_delay` and `code_delay`, however
    /// far behind that leaves it.
    ///
    /// When a model streams faster than `text_delay` and `code_delay` can type
    /// it out, the typewriter speeds up just enough that each line or block
    /// starts typing within `max_latency` of being ready.
    /// While output keeps up, it types at `text_delay` and `code_delay`.
    /// A character already being typed finishes at its own delay first, so a
    /// `text_delay` close to `max_latency` can overshoot it by up to one
    /// character.
    ///
    /// Paragraphs reach the typewriter a line at a time, and lists, tables, and
    /// code blocks a whole block at a time.
    /// A single line or block also takes at most five times `max_latency` to
    /// type out, `1s` at the default; a longer one is typed faster to finish in
    /// time.
    /// That bound is never shorter than a 200-column line takes at
    /// `text_delay`, so lines of prose keep their pace however small
    /// `max_latency` is.
    ///
    /// Accepts the same formats as `text_delay`.
    #[setting(default = "200ms")]
    pub max_latency: DelayDuration,
}

impl TypewriterConfig {
    /// How many times `max_latency` a single line or block may take to type.
    const BLOCK_DURATION_FACTOR: u32 = 5;

    /// Columns of prose a single line or block may always take its full
    /// `text_delay` over.
    const BLOCK_DURATION_FLOOR_COLUMNS: u32 = 200;

    /// Longest a single line or block takes to type out.
    ///
    /// Five times `max_latency`, and at least the time a 200-column line takes
    /// at `text_delay`.
    /// Zero when `max_latency` is zero, which sets no bound.
    #[must_use]
    pub fn max_block_duration(&self) -> Duration {
        let max_latency = Duration::from(self.max_latency);
        if max_latency.is_zero() {
            return Duration::ZERO;
        }

        let floor =
            Duration::from(self.text_delay).saturating_mul(Self::BLOCK_DURATION_FLOOR_COLUMNS);
        max_latency
            .saturating_mul(Self::BLOCK_DURATION_FACTOR)
            .max(floor)
    }
}

impl AssignKeyValue for PartialTypewriterConfig {
    fn assign(&mut self, kv: KvAssignment) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self)?,
            "text_delay" => self.text_delay = kv.try_some_from_str()?,
            "code_delay" => self.code_delay = kv.try_some_from_str()?,
            "max_latency" => self.max_latency = kv.try_some_from_str()?,
            _ => return missing_key(&kv),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialTypewriterConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            text_delay: delta_opt(self.text_delay.as_ref(), next.text_delay),
            code_delay: delta_opt(self.code_delay.as_ref(), next.code_delay),
            max_latency: delta_opt(self.max_latency.as_ref(), next.max_latency),
        }
    }
}

impl FillDefaults for PartialTypewriterConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            text_delay: self.text_delay.or(defaults.text_delay),
            code_delay: self.code_delay.or(defaults.code_delay),
            max_latency: self.max_latency.or(defaults.max_latency),
        }
    }
}

impl ToPartial for TypewriterConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            text_delay: partial_opt(&self.text_delay, defaults.text_delay),
            code_delay: partial_opt(&self.code_delay, defaults.code_delay),
            max_latency: partial_opt(&self.max_latency, defaults.max_latency),
        }
    }
}

/// Typewriter delay duration.
///
/// Parses and serializes using the [`humantime`] format, e.g. `"3ms"`,
/// `"500us"`, `"1s"`, `"0s"` to disable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DelayDuration(Duration);

impl DelayDuration {
    /// Sets the delay to `0`.
    #[must_use]
    pub const fn instant() -> Self {
        Self(Duration::from_secs(0))
    }
}

impl FromStr for DelayDuration {
    type Err = humantime::DurationError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        parse_duration(s).map(Self)
    }
}

impl TryFrom<&str> for DelayDuration {
    type Error = humantime::DurationError;

    fn try_from(s: &str) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl fmt::Display for DelayDuration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        format_duration(self.0).fmt(f)
    }
}

impl Serialize for DelayDuration {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&format_duration(self.0))
    }
}

impl<'de> Deserialize<'de> for DelayDuration {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct DelayVisitor;

        impl<'de> Visitor<'de> for DelayVisitor {
            type Value = DelayDuration;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(
                    "a humantime duration string (e.g. \"3ms\") or a legacy {secs, nanos} object",
                )
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<DelayDuration, E> {
                v.parse().map_err(de::Error::custom)
            }

            // Backwards-compat: stored conversations from before the
            // humantime change serialized `DelayDuration` using `Duration`'s
            // default `{secs, nanos}` representation. Accept that shape on
            // read so existing conversations keep loading; new writes still
            // go out as a humantime string via `Serialize`.
            //
            // This is a tactical patch; the general fix for stored-config
            // schema drift is tracked in RFD D27.
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<DelayDuration, M::Error> {
                let mut secs: u64 = 0;
                let mut nanos: u32 = 0;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "secs" => secs = map.next_value()?,
                        "nanos" => nanos = map.next_value()?,
                        _ => {
                            let _: IgnoredAny = map.next_value()?;
                        }
                    }
                }
                Ok(DelayDuration(Duration::new(secs, nanos)))
            }
        }

        deserializer.deserialize_any(DelayVisitor)
    }
}

impl Schematic for DelayDuration {
    fn schema_name() -> Option<String> {
        Some("DelayDuration".into())
    }

    fn build_schema(mut schema: SchemaBuilder) -> Schema {
        let mut schema = schema.string(schematic::schema::StringType::default());
        schema.set_description(
            "Typewriter delay duration in humantime format (e.g. \"3ms\", \"500us\", \"1s\").",
        );
        schema
    }
}

impl From<DelayDuration> for Duration {
    fn from(delay: DelayDuration) -> Self {
        delay.0
    }
}

#[cfg(test)]
#[path = "typewriter_tests.rs"]
mod tests;
