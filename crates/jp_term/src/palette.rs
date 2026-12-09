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

/// The Rec. 709 luma weights of the red, green, and blue channels, scaled to
/// integers that sum to 10000.
const LUMA_WEIGHTS: [u32; 3] = [2126, 7152, 722];

impl Rgb {
    /// Relative luminance as the Rec. 709 weighted sum of the RGB channels.
    ///
    /// Sufficient for comparing brightness between two colors; not a perceptual
    /// lightness scale.
    fn luminance(self) -> u32 {
        let [r, g, b] = LUMA_WEIGHTS;
        r * u32::from(self.r) + g * u32::from(self.g) + b * u32::from(self.b)
    }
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
        self.background.luminance() > self.foreground.luminance()
    }

    /// Blend the background `percent`% toward the foreground.
    ///
    /// Produces a lighter shade on a dark terminal and a darker shade on a
    /// light terminal.
    /// Values above `100` are clamped to `100`.
    #[must_use]
    pub fn tint(self, percent: u8) -> Color {
        let percent = u16::from(percent.min(100));
        let mix = |from: u8, to: u8| {
            // Half of the divisor is added so the division rounds to nearest.
            let mixed = (u16::from(from) * (100 - percent) + u16::from(to) * percent + 50) / 100;

            // A weighted average of two `u8` values is itself within `u8`.
            u8::try_from(mixed).unwrap_or(u8::MAX)
        };

        let (bg, fg) = (self.background, self.foreground);
        Color::Rgb {
            r: mix(bg.r, fg.r),
            g: mix(bg.g, fg.g),
            b: mix(bg.b, fg.b),
        }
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
