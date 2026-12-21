//! Theme resolution for syntax highlighting.
//!
//! Resolves a [`Theme`] from the user's configuration using [`two_face`]'s
//! bundled theme assets (curated by the `bat` project), and GitHub's light and
//! dark themes, which the documentation site uses (`github-light`,
//! `github-dark`).
//!
//! [`Theme`]: syntect::highlighting::Theme

use syntect::highlighting::{Color as ThemeColor, Theme};
use two_face::theme::{self, EmbeddedLazyThemeSet, EmbeddedThemeName};

use crate::style::Color;

mod github;

/// Default theme for dark terminals and unrecognized theme names.
const DEFAULT_DARK: EmbeddedThemeName = EmbeddedThemeName::GruvboxDark;

/// Default theme for light terminals.
const DEFAULT_LIGHT: EmbeddedThemeName = EmbeddedThemeName::GruvboxLight;

/// Return the default theme name for a light or dark terminal.
#[must_use]
pub fn default_name(light: bool) -> &'static str {
    if light {
        DEFAULT_LIGHT.as_name()
    } else {
        DEFAULT_DARK.as_name()
    }
}

/// Resolve a `syntect` theme by name, or fall back to the default dark theme.
///
/// When `name` is `None`, the default dark theme is used.
///
/// The name is matched against `two_face`'s embedded theme names (e.g.
/// `"Dracula"`, `"Nord"`, `"Monokai Extended"`, `"Solarized (dark)"`).
/// If the name doesn't match any embedded theme, the default is used.
///
/// Returns a cloned `Theme` so callers can own it without lifetime ties to the
/// embedded theme set.
#[must_use]
pub fn resolve(name: Option<&str>) -> Theme {
    let themes = theme::extra();

    name.map_or_else(
        || themes[DEFAULT_DARK].clone(),
        |n| resolve_by_name(&themes, n),
    )
}

/// Convert a syntect [`ThemeColor`] into a terminal [`Color`], or `None` for
/// the terminal's default color.
///
/// `ansi`, `base16`, and `base16-256` themes encode palette colors via the
/// alpha channel: alpha `0x00` means `color.r` is an ANSI 256-color index, and
/// alpha `0x01` means the terminal's default color.
/// All other alpha values are treated as 24-bit RGB.
pub(crate) const fn terminal_color(color: ThemeColor) -> Option<Color> {
    match color.a {
        0 => Some(Color::Ansi256(color.r)),
        1 => None,
        _ => Some(Color::Rgb {
            r: color.r,
            g: color.g,
            b: color.b,
        }),
    }
}

/// Look up a theme by its display name in the embedded set.
fn resolve_by_name(themes: &EmbeddedLazyThemeSet, name: &str) -> Theme {
    if let Some(found) = github::theme(name) {
        return found;
    }
    // Try to find an exact match against the theme's canonical name.
    for &variant in all_theme_names() {
        if variant.as_name().eq_ignore_ascii_case(name) {
            return themes[variant].clone();
        }
    }

    // No match: fall back to the default theme.
    themes[DEFAULT_DARK].clone()
}

/// Whether `name` matches an embedded theme (case-insensitive).
///
/// [`resolve`] silently falls back to the default theme for unknown names;
/// callers can use this to surface a warning for misspelled theme names before
/// resolving.
#[must_use]
pub fn exists(name: &str) -> bool {
    names().any(|known| known.eq_ignore_ascii_case(name))
}

/// The name of every theme [`resolve`] knows: GitHub's two, then the embedded
/// ones.
pub fn names() -> impl Iterator<Item = &'static str> {
    [github::LIGHT, github::DARK]
        .into_iter()
        .chain(all_theme_names().iter().map(|variant| variant.as_name()))
}

/// All embedded theme variants.
#[must_use]
pub const fn all_theme_names() -> &'static [EmbeddedThemeName] {
    use EmbeddedThemeName::{
        Ansi, Base16, Base16_256, Base16EightiesDark, Base16MochaDark, Base16OceanDark,
        Base16OceanLight, ColdarkCold, ColdarkDark, DarkNeon, Dracula, Github, GruvboxDark,
        GruvboxLight, InspiredGithub, Leet, MonokaiExtended, MonokaiExtendedBright,
        MonokaiExtendedLight, MonokaiExtendedOrigin, Nord, OneHalfDark, OneHalfLight,
        SolarizedDark, SolarizedLight, SublimeSnazzy, TwoDark, Zenburn,
    };
    &[
        Ansi,
        Base16,
        Base16EightiesDark,
        Base16MochaDark,
        Base16OceanDark,
        Base16OceanLight,
        Base16_256,
        ColdarkCold,
        ColdarkDark,
        DarkNeon,
        Dracula,
        Github,
        GruvboxDark,
        GruvboxLight,
        InspiredGithub,
        Leet,
        MonokaiExtended,
        MonokaiExtendedBright,
        MonokaiExtendedLight,
        MonokaiExtendedOrigin,
        Nord,
        OneHalfDark,
        OneHalfLight,
        SolarizedDark,
        SolarizedLight,
        SublimeSnazzy,
        TwoDark,
        Zenburn,
    ]
}

#[cfg(test)]
#[path = "theme_tests.rs"]
mod tests;
