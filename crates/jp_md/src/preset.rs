//! Default element stylesheets for each [`DisplayMode`].
//!
//! [`sheet`] builds the effective [`MarkdownStyleSheet`] for the active markup,
//! syntax theme, and caller overrides.

use std::str::FromStr as _;

use syntect::{
    highlighting::{Color as ThemeColor, Highlighter, Theme},
    parsing::ScopeStack,
};

use crate::{
    display::{DisplayMode, Markup},
    style::{
        BlockquoteStyles, CodeBlockStyles, Color, ElementColor, HeadingStyles, Intensity,
        LinkStyles, MarkdownStyleSheet, Style, TableStyles,
    },
    theme::terminal_color,
};

/// Gray used where the theme names no color: the inline code background and the
/// blockquote foreground.
const FALLBACK_GRAY: Color = Color::Ansi256(248);

/// Palette entry of the terminal's green.
const GREEN: Color = Color::Ansi256(2);

/// Palette entry of the terminal's blue.
const BLUE: Color = Color::Ansi256(4);

/// Palette entry of the terminal's magenta.
const MAGENTA: Color = Color::Ansi256(5);

/// Palette entry of the terminal's cyan.
const CYAN: Color = Color::Ansi256(6);

/// Percentage to blend the theme's background color toward its foreground color
/// for rendered code blocks.
const CODE_BG_SHIFT: u16 = 15;

/// The whole that [`CODE_BG_SHIFT`] is a percentage of.
const PERCENT: u16 = 100;

/// Syntect scope paths queried (in priority order) for inline code foreground
/// color.
const CODE_SCOPES: [&str; 2] = [
    "text.html.markdown markup.raw.inline.markdown",
    "source string.quoted.double",
];

/// Build the resolved stylesheet for `markup` and `theme`, with `overrides`
/// applied on top.
///
/// Elements with an explicit per-element display mode inherit that mode's base
/// style; remaining elements use `markup.mode`.
pub fn sheet(markup: &Markup, theme: &Theme, overrides: &MarkdownStyleSheet) -> MarkdownStyleSheet {
    let source = source_sheet(theme);
    let rendered = source.overlay(rendered_sheet(theme));
    let of = |mode: DisplayMode| if mode.is_source() { &source } else { &rendered };

    MarkdownStyleSheet {
        strong: of(markup.strong).strong,
        emph: of(markup.emph).emph,
        underline: of(markup.underline).underline,
        strikethrough: of(markup.strikethrough).strikethrough,
        inline_code: of(markup.inline_code).inline_code,
        code_block: of(markup.code_block).code_block,
        link: of(markup.link).link,
        table: of(markup.table).table,
        ..*of(markup.mode)
    }
    .overlay(*overrides)
}

/// The styles of markdown shown as source.
fn source_sheet(theme: &Theme) -> MarkdownStyleSheet {
    let bold = with_intensity(Intensity::Bold);

    MarkdownStyleSheet {
        heading: HeadingStyles::all(bold),
        inline_code: Style {
            bg: theme_bg(theme).map(ElementColor::Color),
            ..Style::default()
        },
        blockquote: BlockquoteStyles {
            body: Style {
                fg: theme_blockquote_fg(theme).map(ElementColor::Color),
                ..Style::default()
            },
            ..BlockquoteStyles::default()
        },
        strong: bold,
        emph: Style {
            italic: Some(true),
            ..Style::default()
        },
        underline: Style {
            underline: Some(true),
            ..Style::default()
        },
        strikethrough: Style {
            strikethrough: Some(true),
            ..Style::default()
        },
        ..MarkdownStyleSheet::default()
    }
}

/// Additional styles that `rendered` mode overlays on [`source_sheet`] to
/// replace omitted markdown syntax.
///
/// Uses terminal palette colors so prose follows the user's terminal theme.
/// Code elements are the exception: both foreground and background come from
/// the syntax theme so they maintain contrast together.
/// If the theme defines no code background, inline code is styled with
/// foreground color only.
fn rendered_sheet(theme: &Theme) -> MarkdownStyleSheet {
    let bold = with_intensity(Intensity::Bold);
    let dim = with_intensity(Intensity::Dim);
    let colored = |fg| Style {
        fg: Some(ElementColor::Color(fg)),
        ..Style::default()
    };
    let code_fg = theme_code_fg(theme).map(ElementColor::Color);
    let code_background = code_bg(theme).map(ElementColor::Color);

    MarkdownStyleSheet {
        heading: HeadingStyles {
            h1: colored(MAGENTA),
            h2: colored(CYAN),
            h3: colored(GREEN),
            ..HeadingStyles::default()
        },
        heading_marker: HeadingStyles::all(dim),
        bullet_marker: dim,
        inline_code: Style {
            fg: code_fg,
            bg: code_background,
            ..Style::default()
        },
        code_block: CodeBlockStyles {
            background: code_background,
            label: Style {
                fg: code_fg,
                intensity: Some(Intensity::Dim),
                ..Style::default()
            },
        },
        blockquote: BlockquoteStyles {
            marker: dim,
            ..BlockquoteStyles::default()
        },
        link: LinkStyles {
            label: Style {
                fg: Some(ElementColor::Color(BLUE)),
                underline: Some(true),
                ..Style::default()
            },
            url: dim,
        },
        thematic_break: dim,
        table: TableStyles {
            border: dim,
            header: bold,
        },
        ..MarkdownStyleSheet::default()
    }
}

/// A style that sets `intensity` and nothing else.
fn with_intensity(intensity: Intensity) -> Style {
    Style {
        intensity: Some(intensity),
        ..Style::default()
    }
}

/// The theme's background color: gray when the theme has no such setting, and
/// `None` when the theme uses the terminal's own background.
fn theme_bg(theme: &Theme) -> Option<Color> {
    theme
        .settings
        .background
        .map_or(Some(FALLBACK_GRAY), terminal_color)
}

/// Compute the background color for rendered code blocks, or `None` if the
/// theme provides none.
///
/// For RGB themes, blends the theme background [`CODE_BG_SHIFT`]% toward the
/// foreground so the block stands out on matching terminals.
/// For palette-indexed themes (such as `base16`), falls back to the theme's
/// gutter color.
fn code_bg(theme: &Theme) -> Option<Color> {
    let settings = &theme.settings;
    let rgb = |color: Option<ThemeColor>| match color.and_then(terminal_color) {
        Some(Color::Rgb { r, g, b }) => Some((r, g, b)),
        _ => None,
    };

    if let (Some(bg), Some(fg)) = (rgb(settings.background), rgb(settings.foreground)) {
        return Some(Color::Rgb {
            r: blend_channel(bg.0, fg.0),
            g: blend_channel(bg.1, fg.1),
            b: blend_channel(bg.2, fg.2),
        });
    }

    settings.gutter.and_then(terminal_color)
}

/// Blend a single RGB channel [`CODE_BG_SHIFT`]% from `from` toward `to`.
fn blend_channel(from: u8, to: u8) -> u8 {
    // Half of the divisor is added so the division rounds to nearest.
    let mixed =
        (u16::from(from) * (PERCENT - CODE_BG_SHIFT) + u16::from(to) * CODE_BG_SHIFT + PERCENT / 2)
            / PERCENT;

    // A weighted average of two `u8` values is itself within `u8`.
    u8::try_from(mixed).unwrap_or(u8::MAX)
}

/// The foreground of code quoted in prose: the first color the theme gives one
/// of [`CODE_SCOPES`] that differs from its plain text.
///
/// Falls back to the theme's plain foreground when it colors none of them.
fn theme_code_fg(theme: &Theme) -> Option<Color> {
    let highlighter = Highlighter::new(theme);
    let plain = highlighter.get_default().foreground;

    CODE_SCOPES
        .iter()
        .filter_map(|scopes| ScopeStack::from_str(scopes).ok())
        .map(|stack| highlighter.style_for_stack(stack.as_slice()).foreground)
        .find(|fg| *fg != plain)
        .or(theme.settings.foreground)
        .and_then(terminal_color)
}

/// The foreground color of quoted text: the theme's gutter foreground, gray
/// when the theme has no such setting, and `None` when the theme uses the
/// terminal's own foreground for it.
fn theme_blockquote_fg(theme: &Theme) -> Option<Color> {
    theme
        .settings
        .gutter_foreground
        .map_or(Some(FALLBACK_GRAY), terminal_color)
}
