//! Duration settings stored as a whole number of one unit.
//!
//! Settings such as `delay_secs` and `interval_ms` hold an integer in the unit
//! their name ends in.
//! They accept that integer, or a duration string such as `"90s"`, `"5m"`,
//! `"24h"`, or `"1h 30m"`, which is converted to the setting's unit.

use std::{fmt, marker::PhantomData, time::Duration};

use schematic::{Schema, SchemaBuilder, schema::StringType};
use serde::de::{self, Deserializer, Visitor};

/// The unit a duration setting stores its value in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurationUnit {
    /// Whole seconds, for settings ending in `_secs`.
    Seconds,

    /// Whole milliseconds, for settings ending in `_ms`.
    Milliseconds,
}

impl DurationUnit {
    /// The unit's plural name, for error messages.
    const fn name(self) -> &'static str {
        match self {
            Self::Seconds => "seconds",
            Self::Milliseconds => "milliseconds",
        }
    }

    /// One of this unit.
    const fn length(self) -> Duration {
        match self {
            Self::Seconds => Duration::from_secs(1),
            Self::Milliseconds => Duration::from_millis(1),
        }
    }

    /// Parse `value` as a whole number of this unit.
    ///
    /// A bare integer is taken as a count of this unit.
    /// Anything else is parsed as a [`humantime`] duration, which must be a
    /// whole multiple of this unit and fit in `T`.
    ///
    /// # Errors
    ///
    /// Returns an error if `value` is neither an integer nor a duration, has a
    /// remainder smaller than this unit, or is too large for `T`.
    pub fn parse<T: TryFrom<u64>>(self, value: &str) -> Result<T, DurationSettingError> {
        let value = value.trim();

        let count = match value.parse::<u64>() {
            Ok(count) => count,
            Err(_) => self.count(value, humantime::parse_duration(value))?,
        };

        T::try_from(count).map_err(|_| DurationSettingError::OutOfRange {
            value: value.to_owned(),
            unit: self.name(),
        })
    }

    /// Convert a parsed duration to a whole count of this unit.
    fn count(
        self,
        value: &str,
        parsed: Result<Duration, humantime::DurationError>,
    ) -> Result<u64, DurationSettingError> {
        let duration = parsed.map_err(|error| DurationSettingError::Invalid {
            value: value.to_owned(),
            unit: self.name(),
            error,
        })?;

        let unit = self.length().as_nanos();
        let nanos = duration.as_nanos();
        if nanos % unit != 0 {
            return Err(DurationSettingError::Fractional {
                value: value.to_owned(),
                unit: self.name(),
            });
        }

        u64::try_from(nanos / unit).map_err(|_| DurationSettingError::OutOfRange {
            value: value.to_owned(),
            unit: self.name(),
        })
    }
}

/// A duration setting value that cannot be stored in the setting's unit.
#[derive(Debug, thiserror::Error)]
pub enum DurationSettingError {
    /// The value is neither an integer nor a duration string.
    #[error(
        "`{value}` is not a number of {unit} or a duration such as `90s`, `5m` or `24h`: {error}"
    )]
    Invalid {
        /// The value as written.
        value: String,

        /// The setting's unit.
        unit: &'static str,

        /// The duration parse error.
        #[source]
        error: humantime::DurationError,
    },

    /// The duration has a remainder smaller than the setting's unit.
    #[error("`{value}` is not a whole number of {unit}")]
    Fractional {
        /// The value as written.
        value: String,

        /// The setting's unit.
        unit: &'static str,
    },

    /// The duration is too large for the setting.
    #[error("`{value}` is too large for a setting in {unit}")]
    OutOfRange {
        /// The value as written.
        value: String,

        /// The setting's unit.
        unit: &'static str,
    },
}

/// The string shape a duration setting accepts, for the schema.
///
/// The integer is described by the field's own type.
// qual:api
// Referenced only from `#[setting(schema_union_with = ...)]`, which rustqual
// doesn't read as a use (T-1p3vmh4).
#[must_use]
pub fn duration_input_shapes(schema: &SchemaBuilder) -> Vec<Schema> {
    let mut string = schema.nest().string(StringType::default());
    string.set_description("A duration such as \"90s\", \"5m\", \"24h\" or \"1h 30m\".");
    vec![string]
}

/// Deserialize a `_secs` setting from an integer or a duration string.
pub(crate) fn deserialize_secs<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: TryFrom<u64>,
{
    deserializer.deserialize_any(DurationVisitor::new(DurationUnit::Seconds))
}

/// Deserialize a `_ms` setting from an integer or a duration string.
pub(crate) fn deserialize_millis<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: TryFrom<u64>,
{
    deserializer.deserialize_any(DurationVisitor::new(DurationUnit::Milliseconds))
}

/// Reads a duration setting into a count of `unit`, stored as `T`.
struct DurationVisitor<T> {
    /// The setting's unit.
    unit: DurationUnit,

    /// The integer type the setting holds.
    target: PhantomData<T>,
}

impl<T> DurationVisitor<T> {
    /// A visitor for a setting in `unit`.
    const fn new(unit: DurationUnit) -> Self {
        Self {
            unit,
            target: PhantomData,
        }
    }
}

impl<'de, T: TryFrom<u64>> Visitor<'de> for DurationVisitor<T> {
    type Value = Option<T>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "a number of {} or a duration string such as \"5m\"",
            self.unit.name()
        )
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        T::try_from(v).map(Some).map_err(|_| {
            E::custom(DurationSettingError::OutOfRange {
                value: v.to_string(),
                unit: self.unit.name(),
            })
        })
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
        match u64::try_from(v) {
            Ok(v) => self.visit_u64(v),
            Err(_) => Err(E::invalid_value(de::Unexpected::Signed(v), &self)),
        }
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        self.unit.parse(v).map(Some).map_err(E::custom)
    }

    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

#[cfg(test)]
#[path = "duration_tests.rs"]
mod tests;
