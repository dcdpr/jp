//! The size limit on a tool response sent to the assistant.
//!
//! ```toml
//! [conversation.tools.'*']
//! size_threshold = "256KB"
//!
//! [conversation.tools.cargo_expand]
//! size_threshold = "unlimited"
//! ```

use std::{fmt, str::FromStr};

use schematic::{HandlerError, Schema, SchemaBuilder, Schematic};
use serde::{Deserialize, Serialize};

use crate::{BoxedError, types::byte_size::ByteSize};

/// Maximum size of a tool response recorded in the conversation and sent to the
/// assistant.
///
/// Written as `"unlimited"`, a human-readable size (`"256KB"`, `"1MB"`), or a
/// byte count.
/// Unit suffixes are binary: `1KB` is 1024 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeThreshold {
    /// No limit.
    Unlimited,

    /// Truncate responses exceeding this byte size.
    Bytes(ByteSize),
}

impl SizeThreshold {
    /// Default threshold when unset: 256 KB.
    ///
    /// Must match `#[setting(default = ...)]` on
    /// `ToolsDefaultsConfig::size_threshold`.
    pub const DEFAULT: Self = Self::Bytes(ByteSize::from_bytes(256 * 1024));

    /// Minimum accepted finite threshold: 1 KB.
    ///
    /// Ensures room for response content alongside the truncation marker.
    pub const MIN: ByteSize = ByteSize::from_bytes(1024);

    /// Return the limit in bytes, or `None` when unlimited.
    #[must_use]
    pub const fn bytes(self) -> Option<ByteSize> {
        match self {
            Self::Unlimited => None,
            Self::Bytes(size) => Some(size),
        }
    }
}

impl Default for SizeThreshold {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl FromStr for SizeThreshold {
    type Err = BoxedError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.trim().eq_ignore_ascii_case("unlimited") {
            return Ok(Self::Unlimited);
        }

        s.parse::<ByteSize>()
            .map(Self::Bytes)
            .map_err(|error| format!("{error}, or `unlimited`").into())
    }
}

impl TryFrom<&str> for SizeThreshold {
    type Error = HandlerError;

    fn try_from(s: &str) -> Result<Self, Self::Error> {
        s.parse()
            .map_err(|error: BoxedError| HandlerError::new(error.to_string()))
    }
}

impl fmt::Display for SizeThreshold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unlimited => f.write_str("unlimited"),
            Self::Bytes(size) => size.fmt(f),
        }
    }
}

impl Serialize for SizeThreshold {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for SizeThreshold {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SizeThresholdVisitor;

        impl serde::de::Visitor<'_> for SizeThresholdVisitor {
            type Value = SizeThreshold;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a byte count, a size string like `256KB`, or `unlimited`")
            }

            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<SizeThreshold, E> {
                Ok(SizeThreshold::Bytes(ByteSize::from_bytes(v)))
            }

            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<SizeThreshold, E> {
                u64::try_from(v)
                    .map(|v| SizeThreshold::Bytes(ByteSize::from_bytes(v)))
                    .map_err(|_| E::custom(format!("size must be non-negative, got `{v}`")))
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<SizeThreshold, E> {
                v.parse().map_err(E::custom)
            }
        }

        deserializer.deserialize_any(SizeThresholdVisitor)
    }
}

impl Schematic for SizeThreshold {
    fn schema_name() -> Option<String> {
        Some("SizeThreshold".to_owned())
    }

    fn build_schema(mut schema: SchemaBuilder) -> Schema {
        // Match `Deserialize`: a byte count or a string (`"256KB"`,
        // `"unlimited"`).
        schema.union(schematic::schema::UnionType {
            variants_types: vec![
                Box::new(schema.infer::<u64>()),
                Box::new(schema.infer::<String>()),
            ],
            ..Default::default()
        })
    }
}

#[cfg(test)]
#[path = "size_threshold_tests.rs"]
mod tests;
