//! Terminal foreground and background color detection.
//!
//! [`detect`] queries the terminal for its default foreground and background
//! colors.
//! [`TerminalPalette::tint`] blends the background toward the foreground so
//! text rendered in the terminal's foreground remains readable on both light
//! and dark terminals.

use std::time::Duration;

pub use terminal_colorsaurus::Error as DetectError;
use terminal_colorsaurus::{Color as ReportedColor, QueryOptions, color_palette};

use crate::color::Color;

/// A 24-bit RGB color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    /// Red channel.
    pub r: u8,
    /// Green channel.
    pub g: u8,
    /// Blue channel.
    pub b: u8,
}

impl From<Rgb> for Color {
    fn from(Rgb { r, g, b }: Rgb) -> Self {
        Self::Rgb { r, g, b }
    }
}

/// The terminal's default foreground and background colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalPalette {
    /// Default text color.
    pub foreground: Rgb,
    /// Default background color.
    pub background: Rgb,
}

impl TerminalPalette {
    /// Return `true` if the background is lighter than the foreground.
    ///
    /// Comparing the two colors directly distinguishes light and dark schemes
    /// even when both colors are muted (such as Solarized Light).
    #[must_use]
    pub fn is_light(self) -> bool {
        // Both colors are RGB, so both have a luminance.
        Color::from(self.background).luminance() > Color::from(self.foreground).luminance()
    }

    /// Blend the background `percent`% toward the foreground.
    ///
    /// Produces a lighter shade on a dark terminal and a darker shade on a
    /// light terminal.
    /// Values above `100` are clamped to `100`.
    #[must_use]
    pub fn tint(self, percent: u8) -> Color {
        let background = Color::from(self.background);

        // Both colors are RGB, so the blend always has a result.
        background
            .blend(self.foreground.into(), percent)
            .unwrap_or(background)
    }
}

/// Query the controlling terminal for its foreground and background colors.
///
/// Sends `OSC 10` and `OSC 11` queries to the terminal and waits at most
/// `timeout` for the response.
/// The terminal is in raw mode while waiting, so nothing else may write to it
/// or read from it until this returns.
///
/// # Errors
///
/// Fails when there is no controlling terminal, when the terminal does not
/// answer these queries (or `TERM` is `dumb`), when its response cannot be
/// parsed, or when it does not respond within `timeout`.
pub fn detect(timeout: Duration) -> Result<TerminalPalette, DetectError> {
    let mut options = QueryOptions::default();
    options.timeout = timeout;

    let palette = color_palette(options)?;
    let rgb = |color: ReportedColor| {
        let (r, g, b) = color.scale_to_8bit();
        Rgb { r, g, b }
    };

    Ok(TerminalPalette {
        foreground: rgb(palette.foreground),
        background: rgb(palette.background),
    })
}

#[cfg(test)]
#[path = "palette_tests.rs"]
mod tests;
