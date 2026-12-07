//! Ollama API configuration.
//!
//! ```toml
//! [providers.llm.ollama]
//! base_url = "http://localhost:11434"
//! keep_alive_secs = "24h"
//! ```

use std::{fmt, str::FromStr};

use schematic::{
    Config, ConfigError, HandlerError, Schema, SchemaBuilder, Schematic,
    schema::{EnumType, IntegerKind, IntegerType, LiteralValue, UnionType},
};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    assignment::{AssignKeyValue, AssignResult, KvAssignment, missing_key},
    delta::{PartialConfigDelta, delta_opt, delta_opt_at, path},
    fill::FillDefaults,
    partial::{ToPartial, partial_opt},
    types::duration::{DurationSettingError, DurationUnit, duration_input_shapes},
    validate::Validator,
};

/// The longest keep-alive Ollama accepts, in seconds.
///
/// Ollama reads a keep-alive as a signed 64-bit count of nanoseconds.
pub const MAX_KEEP_ALIVE_SECS: u64 = i64::MAX.unsigned_abs() / 1_000_000_000;

/// Ollama API configuration.
#[derive(Debug, Clone, PartialEq, Config)]
#[config(rename_all = "snake_case")]
pub struct OllamaConfig {
    /// The base URL to use for API requests.
    ///
    /// The default is `http://localhost:11434`, which is the default URL for
    /// Ollama.
    #[setting(default = "http://localhost:11434")]
    pub base_url: String,

    /// How long Ollama keeps a model loaded after a request.
    ///
    /// If unset, the Ollama server's default applies: 5 minutes, unless the
    /// server sets `OLLAMA_KEEP_ALIVE`.
    /// Accepted values:
    ///
    /// - a number of seconds, or a duration such as `"30m"` or `"24h"`
    /// - `"forever"`: keep the model loaded until the server stops
    /// - `"unload"` or `0`: unload the model when the request completes
    ///
    /// <!-- end list -->
    ///
    /// ```toml
    /// [providers.llm.ollama]
    /// keep_alive_secs = "24h"
    /// ```
    pub keep_alive_secs: Option<KeepAlive>,
}

impl Validator for OllamaConfig {
    /// Rejects a `keep_alive_secs` longer than Ollama can represent.
    fn validate(&self) -> Result<(), ConfigError> {
        if let Some(KeepAlive::Secs(secs)) = self.keep_alive_secs
            && secs > MAX_KEEP_ALIVE_SECS
        {
            return Err(HandlerError::new(format!(
                "providers.llm.ollama.keep_alive_secs is {secs} seconds, more than the \
                 {MAX_KEEP_ALIVE_SECS} Ollama accepts; use \"forever\" to keep the model loaded"
            ))
            .into());
        }

        Ok(())
    }
}

impl AssignKeyValue for PartialOllamaConfig {
    fn assign(&mut self, kv: KvAssignment) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self)?,
            "base_url" => self.base_url = kv.try_some_string()?,
            "keep_alive_secs" => self.keep_alive_secs = kv.try_some_number_or_from_str()?,
            _ => return missing_key(&kv),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialOllamaConfig {
    fn delta(&self, next: Self) -> Self {
        Self {
            base_url: delta_opt(self.base_url.as_ref(), next.base_url),
            keep_alive_secs: delta_opt(self.keep_alive_secs.as_ref(), next.keep_alive_secs),
        }
    }

    fn delta_with_unsets(&self, next: Self, prefix: &str, unsets: &mut Vec<String>) -> Self {
        Self {
            base_url: delta_opt(self.base_url.as_ref(), next.base_url),
            keep_alive_secs: delta_opt_at(
                &path(prefix, "keep_alive_secs"),
                self.keep_alive_secs.as_ref(),
                next.keep_alive_secs,
                unsets,
            ),
        }
    }
}

impl FillDefaults for PartialOllamaConfig {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            base_url: self.base_url.or(defaults.base_url),
            keep_alive_secs: self.keep_alive_secs.or(defaults.keep_alive_secs),
        }
    }
}

impl ToPartial for OllamaConfig {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            base_url: partial_opt(&self.base_url, defaults.base_url),
            keep_alive_secs: self.keep_alive_secs,
        }
    }
}

/// How long Ollama keeps a model loaded after a request.
///
/// Written as a number of seconds, a duration string such as `"24h"`,
/// `"forever"`, or `"unload"`.
/// `0` reads as `"unload"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepAlive {
    /// Keep the model loaded until the server stops.
    Forever,

    /// Unload the model when the request completes.
    Unload,

    /// Keep the model loaded for this many seconds after the request.
    ///
    /// Never `0`, which is [`Self::Unload`].
    Secs(u64),
}

impl KeepAlive {
    /// A keep-alive of `secs` seconds, where `0` unloads the model.
    const fn from_secs(secs: u64) -> Self {
        match secs {
            0 => Self::Unload,
            secs => Self::Secs(secs),
        }
    }
}

/// A keep-alive value that is not a duration, `"forever"`, or `"unload"`.
#[derive(Debug, thiserror::Error)]
pub enum KeepAliveParseError {
    /// A negative number, which Ollama reads as "forever".
    #[error("`{0}` is negative; use \"forever\" to keep the model loaded")]
    Negative(String),

    /// Not a whole number of seconds or a duration string.
    #[error(transparent)]
    Duration(#[from] DurationSettingError),
}

impl FromStr for KeepAlive {
    type Err = KeepAliveParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let text = s.trim();

        match text {
            "forever" => Ok(Self::Forever),
            "unload" => Ok(Self::Unload),
            _ if text.parse::<i64>().is_ok_and(i64::is_negative) => {
                Err(KeepAliveParseError::Negative(text.to_owned()))
            }
            _ => Ok(Self::from_secs(DurationUnit::Seconds.parse(text)?)),
        }
    }
}

impl Serialize for KeepAlive {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Forever => serializer.serialize_str("forever"),
            Self::Unload => serializer.serialize_str("unload"),
            Self::Secs(secs) => serializer.serialize_u64(*secs),
        }
    }
}

impl<'de> Deserialize<'de> for KeepAlive {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        /// Reads a keep-alive from a number or a string.
        struct KeepAliveVisitor;

        impl de::Visitor<'_> for KeepAliveVisitor {
            type Value = KeepAlive;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(
                    "a number of seconds, a duration such as \"24h\", \"forever\", or \"unload\"",
                )
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(KeepAlive::from_secs(v))
            }

            // TOML hands every integer to `visit_i64`, whatever its sign.
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                u64::try_from(v)
                    .map(KeepAlive::from_secs)
                    .map_err(|_| E::custom(KeepAliveParseError::Negative(v.to_string())))
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                v.parse().map_err(E::custom)
            }
        }

        deserializer.deserialize_any(KeepAliveVisitor)
    }
}

impl Schematic for KeepAlive {
    fn schema_name() -> Option<String> {
        Some("KeepAlive".to_owned())
    }

    fn build_schema(mut schema: SchemaBuilder) -> Schema {
        let mut variants = vec![
            schema.nest().enumerable(EnumType::new([
                LiteralValue::String("forever".into()),
                LiteralValue::String("unload".into()),
            ])),
            schema
                .nest()
                .integer(IntegerType::new_kind(IntegerKind::U64)),
        ];
        variants.extend(duration_input_shapes(&schema));

        schema.union(UnionType::new_any(variants))
    }
}

#[cfg(test)]
#[path = "ollama_tests.rs"]
mod tests;
