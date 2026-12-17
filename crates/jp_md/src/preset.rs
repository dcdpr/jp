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
        LinkStyles, MarkdownStyleSheet, Stripe, Style, TableStyles,
    },
    theme::terminal_color,
};

/// Gray used for the color of quoted text when the theme names no gutter
/// foreground.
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
/// for the background of code.
///
/// Under `gruvbox-dark` this is `#3c3a36` on `#282828`, close to the theme's
/// own raised surface color `#3c3836`.
const CODE_BG_SHIFT: u8 = 10;

/// Percentage to move the background under a table toward white, or toward
/// black on a light background, for the background of a striped row.
const STRIPE_BG_SHIFT: u8 = 5;

/// White, which a stripe on a dark background moves toward.
const WHITE: Color = Color::Rgb {
    r: 0xff,
    g: 0xff,
    b: 0xff,
};

/// Black, which a stripe on a light background moves toward.
const BLACK: Color = Color::Rgb { r: 0, g: 0, b: 0 };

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
    let rendered = source.overlay(rendered_sheet());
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
///
/// Prose takes colors from the terminal's own palette, so it follows the
/// terminal's color scheme.
/// Code takes its foreground and background from the syntax theme, so the two
/// stay readable together.
/// If the theme has no background to offer, inline code is marked by its
/// foreground alone.
/// Syntax characters are dim, so the text they mark stands out from them.
fn source_sheet(theme: &Theme) -> MarkdownStyleSheet {
    let bold = with_intensity(Intensity::Bold);
    let dim = with_intensity(Intensity::Dim);
    let code_fg = theme_code_fg(theme).map(ElementColor::Color);
    let code_background = code_bg(theme).map(ElementColor::Color);

    MarkdownStyleSheet {
        heading: heading_styles(),
        heading_marker: HeadingStyles::all(dim),
        bullet_marker: dim,
        inline_code: Style {
            fg: code_fg,
            bg: code_background,
            ..Style::default()
        },
        code_block: CodeBlockStyles {
            background: code_background,
            label: colored(code_fg),
        },
        blockquote: BlockquoteStyles {
            marker: dim,
            body: colored(theme_blockquote_fg(theme).map(ElementColor::Color)),
        },
        // The renderer underlines a label only when it is a hyperlink.
        link: LinkStyles {
            label: colored(Some(ElementColor::Color(BLUE))),
            url: dim,
        },
        thematic_break: dim,
        delimiter: dim,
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
        table: TableStyles {
            border: dim,
            header: bold,
            stripe: Some(Stripe::Auto),
            ..TableStyles::default()
        },
        ..MarkdownStyleSheet::default()
    }
}

/// Styles that `rendered` mode lays over [`source_sheet`].
///
/// The language line of a code block stands in for its opening fence, which
/// source shows dim, so the language is dim as well.
fn rendered_sheet() -> MarkdownStyleSheet {
    MarkdownStyleSheet {
        code_block: CodeBlockStyles {
            label: with_intensity(Intensity::Dim),
            ..CodeBlockStyles::default()
        },
        ..MarkdownStyleSheet::default()
    }
}

/// Bold headings, with the top three levels colored by the terminal's palette.
fn heading_styles() -> HeadingStyles {
    let bold = |fg: Option<Color>| Style {
        intensity: Some(Intensity::Bold),
        ..colored(fg.map(ElementColor::Color))
    };

    HeadingStyles {
        h1: bold(Some(MAGENTA)),
        h2: bold(Some(CYAN)),
        h3: bold(Some(GREEN)),
        ..HeadingStyles::all(bold(None))
    }
}

/// A style that sets the foreground to `fg` and nothing else.
fn colored(fg: Option<ElementColor>) -> Style {
    Style {
        fg,
        ..Style::default()
    }
}

/// A style that sets `intensity` and nothing else.
fn with_intensity(intensity: Intensity) -> Style {
    Style {
        intensity: Some(intensity),
        ..Style::default()
    }
}

/// Compute the background color of code, or `None` if the theme provides none.
///
/// For RGB themes, blends the theme background [`CODE_BG_SHIFT`]% toward the
/// foreground so the block stands out on matching terminals.
/// For palette-indexed themes (such as `base16`), falls back to the theme's
/// gutter color.
fn code_bg(theme: &Theme) -> Option<Color> {
    let settings = &theme.settings;
    let color = |color: Option<ThemeColor>| color.and_then(terminal_color);

    color(settings.background)
        .zip(color(settings.foreground))
        .and_then(|(bg, fg)| bg.blend(fg, CODE_BG_SHIFT))
        .or_else(|| color(settings.gutter))
}

/// Compute the background of a striped table row drawn on `base`, or `None`
/// when `base` cannot be shaded.
///
/// Moves `base` [`STRIPE_BG_SHIFT`]% toward white, or toward black when `base`
/// is light.
/// The text on a stripe is in the terminal's own color, which reads well on
/// `base`, so a small shift in either direction keeps it readable.
///
/// A palette `base`, such as reasoning has on a terminal without 24-bit color,
/// is shaded through its RGB value and mapped back to the palette, so the
/// stripe can be drawn wherever its background can.
/// The terminal's own 16 colors have no known RGB value to shade, and a shade
/// that maps back to `base` itself would not tell the rows apart.
pub fn stripe_bg(base: Color) -> Option<Color> {
    let toward = if base.is_light()? { BLACK } else { WHITE };
    let shade = base.to_rgb()?.blend(toward, STRIPE_BG_SHIFT)?;
    let shade = if matches!(base, Color::Ansi256(_)) {
        shade.to_ansi256()
    } else {
        shade
    };

    (shade != base).then_some(shade)
}

/// The border of a striped row when its background cannot be shaded.
///
/// Normal intensity in the terminal's own text color, against the dim border of
/// the other rows, so it reads on a terminal whose colors are unknown.
pub fn stripe_fallback_border() -> Style {
    with_intensity(Intensity::Normal)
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

#[cfg(test)]
#[path = "preset_tests.rs"]
mod tests;
