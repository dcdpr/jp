// The theme rules in this file come from primer/github-vscode-theme
// (https://github.com/primer/github-vscode-theme), under this license:
//
// MIT License
//
// Copyright (c) 2020 Primer
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

//! Bundled `github-light` and `github-dark` syntax highlighting themes.
//!
//! Rules are taken from `tm-themes` (`primer/github-vscode-theme`) under the
//! MIT license above.
//! Both themes target the same `TextMate` scopes, so each rule stores the light
//! and dark colors together.

use std::str::FromStr as _;

use syntect::highlighting::{
    Color, FontStyle, ScopeSelectors, StyleModifier, Theme, ThemeItem, ThemeSettings,
};

/// Light GitHub theme name.
pub const LIGHT: &str = "github-light";

/// Dark GitHub theme name.
pub const DARK: &str = "github-dark";

/// Default foreground color for `github-light`.
const LIGHT_TEXT: Color = color(0x0024_292e);

/// Default background color for `github-light`.
const LIGHT_PAGE: Color = color(0x00ff_ffff);

/// Default foreground color for `github-dark`.
const DARK_TEXT: Color = color(0x00e1_e4e8);

/// Default background color for `github-dark`.
const DARK_PAGE: Color = color(0x0024_292e);

/// Light theme selection color (`#0366d6` at 15% opacity).
const LIGHT_SELECTION: Color = Color {
    r: 0x03,
    g: 0x66,
    b: 0xd6,
    a: 0x25,
};

/// Dark theme selection color (`#3392ff` at 27% opacity).
const DARK_SELECTION: Color = Color {
    r: 0x33,
    g: 0x92,
    b: 0xff,
    a: 0x44,
};

/// Shared scope rule for both GitHub themes.
struct Rule {
    /// Comma-separated `TextMate` scope selectors.
    scopes: &'static str,

    /// Light theme foreground (`0x00rrggbb`).
    light: Option<u32>,

    /// Dark theme foreground (`0x00rrggbb`).
    dark: Option<u32>,

    /// Optional `(light, dark)` background colors (`0x00rrggbb`).
    background: Option<(u32, u32)>,

    /// Space-separated font styles (`bold`, `italic`, `underline`).
    style: &'static str,
}

/// Construct a foreground-only scope rule.
const fn rule(scopes: &'static str, light: u32, dark: u32) -> Rule {
    Rule {
        scopes,
        light: Some(light),
        dark: Some(dark),
        background: None,
        style: "",
    }
}

/// Construct a scope rule with foreground colors and a font style.
const fn styled(scopes: &'static str, light: u32, dark: u32, style: &'static str) -> Rule {
    Rule {
        style,
        ..rule(scopes, light, dark)
    }
}

/// Theme rules in precedence order (later rules win on equal specificity).
const RULES: &[Rule] = &[
    rule(
        "comment, punctuation.definition.comment, string.comment",
        0x006a_737d,
        0x006a_737d,
    ),
    rule(
        "constant, entity.name.constant, variable.other.constant, variable.other.enummember, \
         variable.language",
        0x0000_5cc5,
        0x0079_b8ff,
    ),
    rule("entity, entity.name", 0x006f_42c1, 0x00b3_92f0),
    rule("variable.parameter.function", 0x0024_292e, 0x00e1_e4e8),
    rule("entity.name.tag", 0x0022_863a, 0x0085_e89d),
    rule("keyword", 0x00d7_3a49, 0x00f9_7583),
    rule("storage, storage.type", 0x00d7_3a49, 0x00f9_7583),
    rule(
        "storage.modifier.package, storage.modifier.import, storage.type.java",
        0x0024_292e,
        0x00e1_e4e8,
    ),
    rule(
        "string, punctuation.definition.string, string punctuation.section.embedded source",
        0x0003_2f62,
        0x009e_cbff,
    ),
    rule("support", 0x0000_5cc5, 0x0079_b8ff),
    rule("meta.property-name", 0x0000_5cc5, 0x0079_b8ff),
    rule("variable", 0x00e3_6209, 0x00ff_ab70),
    rule("variable.other", 0x0024_292e, 0x00e1_e4e8),
    styled(
        "invalid.broken, invalid.deprecated, invalid.illegal, invalid.unimplemented",
        0x00b3_1d28,
        0x00fd_aeb7,
        "italic",
    ),
    rule("message.error", 0x00b3_1d28, 0x00fd_aeb7),
    rule("string variable", 0x0000_5cc5, 0x0079_b8ff),
    rule("source.regexp, string.regexp", 0x0003_2f62, 0x00db_edff),
    rule(
        "string.regexp.character-class, string.regexp constant.character.escape, string.regexp \
         source.ruby.embedded, string.regexp string.regexp.arbitrary-repitition",
        0x0003_2f62,
        0x00db_edff,
    ),
    styled(
        "string.regexp constant.character.escape",
        0x0022_863a,
        0x0085_e89d,
        "bold",
    ),
    rule("support.constant", 0x0000_5cc5, 0x0079_b8ff),
    rule("support.variable", 0x0000_5cc5, 0x0079_b8ff),
    rule("meta.module-reference", 0x0000_5cc5, 0x0079_b8ff),
    rule(
        "punctuation.definition.list.begin.markdown",
        0x00e3_6209,
        0x00ff_ab70,
    ),
    styled(
        "markup.heading, markup.heading entity.name",
        0x0000_5cc5,
        0x0079_b8ff,
        "bold",
    ),
    rule("markup.quote", 0x0022_863a, 0x0085_e89d),
    styled("markup.italic", 0x0024_292e, 0x00e1_e4e8, "italic"),
    styled("markup.bold", 0x0024_292e, 0x00e1_e4e8, "bold"),
    Rule {
        scopes: "markup.underline",
        light: None,
        dark: None,
        background: None,
        style: "underline",
    },
    rule("markup.inline.raw", 0x0000_5cc5, 0x0079_b8ff),
    Rule {
        background: Some((0x00ff_eef0, 0x0086_181d)),
        ..rule(
            "markup.deleted, meta.diff.header.from-file, punctuation.definition.deleted",
            0x00b3_1d28,
            0x00fd_aeb7,
        )
    },
    Rule {
        background: Some((0x00f0_fff4, 0x0014_4620)),
        ..rule(
            "markup.inserted, meta.diff.header.to-file, punctuation.definition.inserted",
            0x0022_863a,
            0x0085_e89d,
        )
    },
    Rule {
        background: Some((0x00ff_ebda, 0x00c2_4e00)),
        ..rule(
            "markup.changed, punctuation.definition.changed",
            0x00e3_6209,
            0x00ff_ab70,
        )
    },
    Rule {
        background: Some((0x0000_5cc5, 0x0079_b8ff)),
        ..rule("markup.ignored, markup.untracked", 0x00f6_f8fa, 0x002f_363d)
    },
    styled("meta.diff.range", 0x006f_42c1, 0x00b3_92f0, "bold"),
    rule("meta.diff.header", 0x0000_5cc5, 0x0079_b8ff),
    styled("meta.separator", 0x0000_5cc5, 0x0079_b8ff, "bold"),
    rule("meta.output", 0x0000_5cc5, 0x0079_b8ff),
    rule(
        "brackethighlighter.tag, brackethighlighter.curly, brackethighlighter.round, \
         brackethighlighter.square, brackethighlighter.angle, brackethighlighter.quote",
        0x0058_6069,
        0x00d1_d5da,
    ),
    rule("brackethighlighter.unmatched", 0x00b3_1d28, 0x00fd_aeb7),
    styled(
        "constant.other.reference.link, string.other.link",
        0x0003_2f62,
        0x00db_edff,
        "underline",
    ),
];

/// Return the `github-light` or `github-dark` theme if `name` matches
/// (case-insensitively).
pub fn theme(name: &str) -> Option<Theme> {
    if name.eq_ignore_ascii_case(LIGHT) {
        return Some(build(LIGHT, true));
    }
    if name.eq_ignore_ascii_case(DARK) {
        return Some(build(DARK, false));
    }

    None
}

/// Build the light or dark GitHub [`Theme`] from [`RULES`].
fn build(name: &str, light: bool) -> Theme {
    let (foreground, background, selection) = if light {
        (LIGHT_TEXT, LIGHT_PAGE, LIGHT_SELECTION)
    } else {
        (DARK_TEXT, DARK_PAGE, DARK_SELECTION)
    };
    let pick = |pair: (u32, u32)| if light { pair.0 } else { pair.1 };

    Theme {
        name: Some(name.to_owned()),
        author: Some("GitHub, Inc.".to_owned()),
        settings: ThemeSettings {
            foreground: Some(foreground),
            background: Some(background),
            selection: Some(selection),
            ..ThemeSettings::default()
        },
        scopes: RULES
            .iter()
            .filter_map(|rule| {
                let foreground = if light { rule.light } else { rule.dark };
                Some(ThemeItem {
                    scope: ScopeSelectors::from_str(rule.scopes).ok()?,
                    style: StyleModifier {
                        foreground: foreground.map(color),
                        background: rule.background.map(pick).map(color),
                        font_style: font_style(rule.style),
                    },
                })
            })
            .collect(),
    }
}

/// Convert a `0x00rrggbb` RGB value into an opaque [`Color`].
const fn color(value: u32) -> Color {
    let [_, r, g, b] = value.to_be_bytes();

    Color {
        r,
        g,
        b,
        a: u8::MAX,
    }
}

/// Parse space-separated font style names (`bold`, `italic`, `underline`).
fn font_style(words: &str) -> Option<FontStyle> {
    if words.is_empty() {
        return None;
    }

    Some(
        words
            .split_whitespace()
            .fold(FontStyle::empty(), |style, word| match word {
                "bold" => style | FontStyle::BOLD,
                "italic" => style | FontStyle::ITALIC,
                "underline" => style | FontStyle::UNDERLINE,
                _ => style,
            }),
    )
}

#[cfg(test)]
#[path = "github_tests.rs"]
mod tests;
