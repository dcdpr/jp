//! Terminal color type for configuration values.

use std::{fmt, str::FromStr};

use schematic::{Schema, SchemaBuilder, Schematic};
use serde::{Deserialize, Serialize};

/// A terminal color, either an ANSI 256-color palette index or 24-bit RGB.
///
/// Accepts both integer and string representations:
///
/// - `236` or `"236"` → ANSI 256-color index
/// - `"yellow"` or `"bright_yellow"` → standard named ANSI color (indices
///   `0..=15`)
/// - `"#504945"` → 24-bit RGB
///
/// # Examples
///
/// ```toml
/// # ANSI 256-color
/// background = 236
///
/// # Named ANSI color
/// fg = "yellow"
///
/// # Hex RGB
/// background = "#504945"
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Color {
    /// ANSI 256-color palette index (`0..=255`).
    Ansi256(u8),
    /// 24-bit RGB color.
    Rgb {
        /// Red channel.
        r: u8,
        /// Green channel.
        g: u8,
        /// Blue channel.
        b: u8,
    },
}

impl Schematic for Color {
    fn schema_name() -> Option<String> {
        Some("Color".into())
    }

    fn build_schema(mut schema: SchemaBuilder) -> Schema {
        schema.union(schematic::schema::UnionType {
            variants_types: vec![
                Box::new(schema.infer::<u8>()),
                Box::new(schema.infer::<String>()),
            ],
            ..Default::default()
        })
    }
}

/// Error when parsing a [`Color`] from a string.
#[derive(Debug, thiserror::Error)]
#[error("invalid color: {0:?} (expected a number 0-255, #RRGGBB, or a named ANSI color)")]
pub struct ColorParseError(String);

impl FromStr for Color {
    type Err = ColorParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if let Some(hex) = s.strip_prefix('#') {
            return parse_hex_rgb(hex).ok_or_else(|| ColorParseError(s.to_owned()));
        }

        if let Some(index) = parse_named_ansi(s) {
            return Ok(Self::Ansi256(index));
        }

        s.parse::<u8>()
            .map(Self::Ansi256)
            .map_err(|_| ColorParseError(s.to_owned()))
    }
}

/// Parse a standard named ANSI color (case-insensitive) into its palette index
/// (`0..=15`).
fn parse_named_ansi(s: &str) -> Option<u8> {
    match s.trim().to_ascii_lowercase().as_str() {
        "black" => Some(0),
        "red" => Some(1),
        "green" => Some(2),
        "yellow" => Some(3),
        "blue" => Some(4),
        "magenta" => Some(5),
        "cyan" => Some(6),
        "white" => Some(7),
        "bright_black" | "bright-black" | "gray" | "grey" => Some(8),
        "bright_red" | "bright-red" => Some(9),
        "bright_green" | "bright-green" => Some(10),
        "bright_yellow" | "bright-yellow" => Some(11),
        "bright_blue" | "bright-blue" => Some(12),
        "bright_magenta" | "bright-magenta" => Some(13),
        "bright_cyan" | "bright-cyan" => Some(14),
        "bright_white" | "bright-white" => Some(15),
        _ => None,
    }
}

/// Parse a 6-digit hex string (without `#`) into an RGB color.
fn parse_hex_rgb(hex: &str) -> Option<Color> {
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(Color::Rgb { r, g, b })
}

impl Serialize for Color {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::Ansi256(n) => serializer.serialize_u8(*n),
            Self::Rgb { r, g, b } => serializer.serialize_str(&format!("#{r:02x}{g:02x}{b:02x}")),
        }
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct ColorVisitor;

        impl serde::de::Visitor<'_> for ColorVisitor {
            type Value = Color;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(
                    "an integer 0-255, a hex color string like \"#504945\", or a named ANSI color \
                     like \"yellow\"",
                )
            }

            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                palette_index(v)
            }

            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
                palette_index(v)
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                v.parse().map_err(E::custom)
            }
        }

        deserializer.deserialize_any(ColorVisitor)
    }
}

/// Convert an integer in `0..=255` into an ANSI 256-color palette entry.
fn palette_index<T, E>(index: T) -> Result<Color, E>
where
    T: Copy + fmt::Display + TryInto<u8>,
    E: serde::de::Error,
{
    index
        .try_into()
        .map(Color::Ansi256)
        .map_err(|_| E::custom(format!("color index {index} out of range 0-255")))
}

/// Color setting for a markdown element: an explicit [`Color`], the terminal's
/// default (`"default"`), or inherited from surrounding text (`"inherit"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ElementColor {
    /// Inherit the color of the surrounding text.
    Inherit,
    /// Use the terminal's default color.
    Default,
    /// Use an explicit color.
    Color(Color),
}

impl From<Color> for ElementColor {
    fn from(color: Color) -> Self {
        Self::Color(color)
    }
}

impl Schematic for ElementColor {
    fn schema_name() -> Option<String> {
        Some("ElementColor".into())
    }

    fn build_schema(mut schema: SchemaBuilder) -> Schema {
        schema.union(schematic::schema::UnionType {
            variants_types: vec![
                Box::new(schema.infer::<u8>()),
                Box::new(schema.infer::<String>()),
            ],
            ..Default::default()
        })
    }
}

/// Error when parsing an [`ElementColor`] from a string.
#[derive(Debug, thiserror::Error)]
#[error(
    "invalid color: {0:?} (expected a number 0-255, #RRGGBB, a named ANSI color, `default`, or \
     `inherit`)"
)]
pub struct ElementColorParseError(String);

impl FromStr for ElementColor {
    type Err = ElementColorParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "inherit" => Ok(Self::Inherit),
            "default" => Ok(Self::Default),
            _ => s
                .parse()
                .map(Self::Color)
                .map_err(|_| ElementColorParseError(s.to_owned())),
        }
    }
}

impl Serialize for ElementColor {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::Inherit => serializer.serialize_str("inherit"),
            Self::Default => serializer.serialize_str("default"),
            Self::Color(color) => color.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ElementColor {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct ElementColorVisitor;

        impl serde::de::Visitor<'_> for ElementColorVisitor {
            type Value = ElementColor;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(
                    "an integer 0-255, a hex color string like \"#504945\", a named ANSI color \
                     like \"yellow\", \"default\", or \"inherit\"",
                )
            }

            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                palette_index(v).map(ElementColor::Color)
            }

            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
                palette_index(v).map(ElementColor::Color)
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                v.parse().map_err(E::custom)
            }
        }

        deserializer.deserialize_any(ElementColorVisitor)
    }
}

#[cfg(test)]
#[path = "color_tests.rs"]
mod tests;
