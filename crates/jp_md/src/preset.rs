//! The styles a display mode gives each markdown element.
//!
//! [`sheet`] is the entry point: it returns the style of every element for the
//! display mode and theme in use, with the caller's overrides on top.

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

/// How far the background of code in rendered markdown is moved from the
/// theme's background toward its foreground, in percent.
const CODE_BG_SHIFT: u16 = 15;

/// The scopes a theme is asked about for the color of code quoted in prose,
/// first choice first: inline raw markup, then a string literal.
const CODE_SCOPES: [&str; 2] = [
    "text.html.markdown markup.raw.inline.markdown",
    "source string.quoted.double",
];

/// The style of every element for `markup` and `theme`, with `overrides` on
/// top.
///
/// An element with a display mode of its own takes the style of that mode, so
/// inline code shown as source inside rendered markdown looks the way it does
/// when everything is shown as source.
/// The other elements take the style of the display mode in use.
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
    let bold = Style {
        intensity: Some(Intensity::Bold),
        ..Style::default()
    };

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

/// What rendered markdown adds to [`source_sheet`]: the styles that stand in
/// for the syntax characters it leaves out.
///
/// Colors are the terminal's own palette entries, so they follow the user's
/// color scheme.
/// Code is the exception: it sits on a background taken from the theme, so its
/// foreground comes from the theme too, and the two stay readable together
/// whatever the terminal's own colors are.
/// A theme with no background for code leaves inline code marked by its
/// foreground alone.
fn rendered_sheet(theme: &Theme) -> MarkdownStyleSheet {
    /// Palette entry of the terminal's magenta.
    const MAGENTA: Color = Color::Ansi256(5);
    /// Palette entry of the terminal's cyan.
    const CYAN: Color = Color::Ansi256(6);
    /// Palette entry of the terminal's green.
    const GREEN: Color = Color::Ansi256(2);
    /// Palette entry of the terminal's blue.
    const BLUE: Color = Color::Ansi256(4);

    let bold = Style {
        intensity: Some(Intensity::Bold),
        ..Style::default()
    };
    let dim = Style {
        intensity: Some(Intensity::Dim),
        ..Style::default()
    };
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

/// The theme's background color: gray when the theme has no such setting, and
/// `None` when the theme uses the terminal's own background.
fn theme_bg(theme: &Theme) -> Option<Color> {
    theme
        .settings
        .background
        .map_or(Some(FALLBACK_GRAY), terminal_color)
}

/// The background of code in rendered markdown, or `None` when the theme has
/// none to offer.
///
/// For a theme in RGB colors it is the theme's background, moved
/// [`CODE_BG_SHIFT`] percent of the way toward its foreground.
/// A terminal set to the theme's own colors shows the theme's background as no
/// background at all, which is why it is not used as it is.
///
/// A theme that names those two colors through the terminal's palette leaves
/// nothing to mix.
/// Its gutter background is used in their place: in a base16 theme that is the
/// palette's lighter background.
fn code_bg(theme: &Theme) -> Option<Color> {
    let settings = &theme.settings;
    let rgb = |color: Option<ThemeColor>| match color.and_then(terminal_color) {
        Some(Color::Rgb { r, g, b }) => Some((r, g, b)),
        _ => None,
    };

    if let (Some(bg), Some(fg)) = (rgb(settings.background), rgb(settings.foreground)) {
        return Some(Color::Rgb {
            r: shift(bg.0, fg.0),
            g: shift(bg.1, fg.1),
            b: shift(bg.2, fg.2),
        });
    }

    settings.gutter.and_then(terminal_color)
}

/// A color channel moved [`CODE_BG_SHIFT`] percent of the way from `from` to
/// `to`.
fn shift(from: u8, to: u8) -> u8 {
    let mixed =
        (u16::from(from) * (100 - CODE_BG_SHIFT) + u16::from(to) * CODE_BG_SHIFT + 50) / 100;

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
