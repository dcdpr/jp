//! Convert `jp_config` markdown style settings into `jp_md` rendering types.
//!
//! [`style_sheet`] maps element colors and attributes from
//! `style.markdown.elements`; [`display_overrides`] maps marker text and
//! per-element display modes; [`hyperlinks`] maps
//! `style.markdown.elements.link.hyperlink`.

use jp_config::{
    style::markdown::{
        MarkdownConfig, MarkdownDisplay,
        elements::{
            ElementStyleConfig, HeadingMarkersConfig, HeadingStylesConfig, Hyperlink, Intensity,
            TableStripe,
        },
    },
    types::color::{Color, ElementColor},
};
use jp_md::{
    display::{DisplayMode, DisplayOverrides, HeadingMarkers, Hyperlinks},
    style::{
        BlockquoteStyles, CodeBlockStyles, Color as MdColor, ElementColor as MdElementColor,
        HeadingStyles, Intensity as MdIntensity, LinkStyles, MarkdownStyleSheet, Stripe, Style,
        TableStyles, TaskCheckboxStyles,
    },
    theme,
};
use jp_printer::HyperlinkSupport;
use jp_term::palette::TerminalPalette;
use tracing::warn;

/// Value of `style.markdown.theme` that selects a light or dark theme from the
/// terminal's color scheme.
const AUTO_THEME: &str = "auto";

/// Resolve the syntax highlighting theme name for `markdown` and `palette`.
///
/// An explicit, recognized theme in `style.markdown.theme` is returned as-is.
/// When `style.markdown.theme` is `auto`, unset, or unrecognized, selects
/// `style.markdown.theme_light` on a light terminal and
/// `style.markdown.theme_dark` on a dark terminal (or when `palette` is
/// `None`).
/// If the selected light/dark theme is unrecognized, falls back to JP's
/// built-in default for that scheme.
/// Unrecognized theme names are logged as warnings.
pub(crate) fn theme_name(markdown: &MarkdownConfig, palette: Option<TerminalPalette>) -> &str {
    if let Some(name) = markdown.theme.as_deref()
        && !name.eq_ignore_ascii_case(AUTO_THEME)
    {
        if theme::exists(name) {
            return name;
        }
        warn!(
            name,
            "Unknown theme in `style.markdown.theme`, using `auto`."
        );
    }

    let light = palette.is_some_and(TerminalPalette::is_light);
    let (key, name) = if light {
        ("style.markdown.theme_light", markdown.theme_light.as_str())
    } else {
        ("style.markdown.theme_dark", markdown.theme_dark.as_str())
    };
    if theme::exists(name) {
        return name;
    }

    let fallback = theme::default_name(light);
    warn!(name, key, fallback, "Unknown theme, using the default.");
    fallback
}

/// Convert a `style.markdown.display` value into a [`DisplayMode`].
pub(crate) const fn display_mode(display: MarkdownDisplay) -> DisplayMode {
    match display {
        MarkdownDisplay::Source => DisplayMode::Source,
        MarkdownDisplay::Rendered => DisplayMode::Rendered,
    }
}

/// Convert a [`Color`] into a [`jp_md::style::Color`].
pub(crate) const fn color(color: Color) -> MdColor {
    match color {
        Color::Ansi256(n) => MdColor::Ansi256(n),
        Color::Rgb { r, g, b } => MdColor::Rgb { r, g, b },
    }
}

/// Convert an [`ElementColor`] into a [`jp_md::style::ElementColor`].
const fn element_color(configured: ElementColor) -> MdElementColor {
    match configured {
        ElementColor::Inherit => MdElementColor::Inherit,
        ElementColor::Default => MdElementColor::Default,
        ElementColor::Color(configured) => MdElementColor::Color(color(configured)),
    }
}

/// Build a [`MarkdownStyleSheet`] from `style.markdown.elements`.
pub(crate) fn style_sheet(markdown: &MarkdownConfig) -> MarkdownStyleSheet {
    let elements = &markdown.elements;

    MarkdownStyleSheet {
        heading: heading_styles(&elements.heading),
        heading_marker: heading_marker_styles(&elements.heading_marker),
        bullet_marker: style(&elements.bullet_marker.style()),
        ordered_marker: style(&elements.ordered_marker),
        task_checkbox: TaskCheckboxStyles {
            checked: style(&elements.task_checkbox.checked.style()),
            unchecked: style(&elements.task_checkbox.unchecked.style()),
        },
        inline_code: style(&elements.inline_code.style()),
        math: style(&elements.math),
        code_block: CodeBlockStyles {
            background: elements.code_block.bg.map(element_color),
            label: style(&elements.code_block.label),
        },
        blockquote: BlockquoteStyles {
            marker: style(&elements.blockquote.marker.style()),
            body: style(&elements.blockquote.body),
        },
        link: LinkStyles {
            label: style(&elements.link.label),
            url: style(&elements.link.url),
        },
        thematic_break: style(&elements.thematic_break),
        delimiter: style(&elements.delimiter),
        strong: style(&elements.strong.style()),
        emph: style(&elements.emph.style()),
        underline: style(&elements.underline.style()),
        strikethrough: style(&elements.strikethrough.style()),
        table: TableStyles {
            border: style(&elements.table.border),
            header: style(&elements.table.header),
            stripe: elements.table.stripe.map(|stripe| match stripe {
                TableStripe::Always => Stripe::Always,
                TableStripe::Auto => Stripe::Auto,
                TableStripe::Off => Stripe::Off,
            }),
            stripe_background: elements.table.stripe_bg.map(element_color),
            stripe_border: style(&elements.table.stripe_border),
        },
    }
}

/// Build [`DisplayOverrides`] from `style.markdown.elements`.
pub(crate) fn display_overrides(markdown: &MarkdownConfig) -> DisplayOverrides {
    let elements = &markdown.elements;
    let heading = &elements.heading_marker;

    DisplayOverrides {
        heading_marker: HeadingMarkers {
            h1: heading.h1.text.clone(),
            h2: heading.h2.text.clone(),
            h3: heading.h3.text.clone(),
            h4: heading.h4.text.clone(),
            h5: heading.h5.text.clone(),
            h6: heading.h6.text.clone(),
        },
        bullet_marker: elements.bullet_marker.text.clone(),
        quote_marker: elements.blockquote.marker.text.clone(),
        checked: elements.task_checkbox.checked.text.clone(),
        unchecked: elements.task_checkbox.unchecked.text.clone(),
        strong: elements.strong.display.map(display_mode),
        emph: elements.emph.display.map(display_mode),
        underline: elements.underline.display.map(display_mode),
        strikethrough: elements.strikethrough.display.map(display_mode),
        inline_code: elements.inline_code.display.map(display_mode),
        code_block: elements.code_block.display.map(display_mode),
        link: elements.link.display.map(display_mode),
        table: elements.table.display.map(display_mode),
    }
}

/// Resolve the [`Hyperlinks`] mode from
/// `style.markdown.elements.link.hyperlink` and stdout's [`HyperlinkSupport`].
///
/// An unset `hyperlink` defaults to `auto`.
/// Non-terminal output always resolves to [`Hyperlinks::Off`] regardless of
/// configuration, so `osc8` never omits URLs when output is piped or redirected
/// to a file.
pub(crate) fn hyperlinks(markdown: &MarkdownConfig, support: HyperlinkSupport) -> Hyperlinks {
    if support == HyperlinkSupport::NotTerminal {
        return Hyperlinks::Off;
    }

    match markdown.elements.link.hyperlink.unwrap_or(Hyperlink::Auto) {
        Hyperlink::Auto if support == HyperlinkSupport::Recognized => Hyperlinks::ShowUrl,
        Hyperlink::Auto | Hyperlink::Off => Hyperlinks::Off,
        Hyperlink::Osc8Safe => Hyperlinks::ShowUrl,
        Hyperlink::Osc8 => Hyperlinks::HideUrl,
    }
}

/// The colors and text attributes of one element.
fn style(config: &ElementStyleConfig) -> Style {
    Style {
        fg: config.fg.map(element_color),
        bg: config.bg.map(element_color),
        intensity: config.intensity.map(|intensity| match intensity {
            Intensity::Normal => MdIntensity::Normal,
            Intensity::Bold => MdIntensity::Bold,
            Intensity::Dim => MdIntensity::Dim,
            Intensity::Inherit => MdIntensity::Inherit,
        }),
        italic: config.italic,
        underline: config.underline,
        strikethrough: config.strikethrough,
    }
}

/// The colors and text attributes of heading text, per level.
fn heading_styles(config: &HeadingStylesConfig) -> HeadingStyles {
    HeadingStyles {
        h1: style(&config.h1),
        h2: style(&config.h2),
        h3: style(&config.h3),
        h4: style(&config.h4),
        h5: style(&config.h5),
        h6: style(&config.h6),
    }
}

/// The colors and text attributes of heading markers, per level.
fn heading_marker_styles(config: &HeadingMarkersConfig) -> HeadingStyles {
    HeadingStyles {
        h1: style(&config.h1.style()),
        h2: style(&config.h2.style()),
        h3: style(&config.h3.style()),
        h4: style(&config.h4.style()),
        h5: style(&config.h5.style()),
        h6: style(&config.h6.style()),
    }
}

#[cfg(test)]
#[path = "markdown_tests.rs"]
mod tests;
