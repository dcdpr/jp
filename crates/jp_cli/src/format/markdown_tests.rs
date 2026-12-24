use jp_config::{AppConfig, style::markdown::elements::ElementsConfig};
use jp_md::theme;
use jp_term::palette::Rgb;

use super::*;

const WHITE: Rgb = Rgb {
    r: 0xff,
    g: 0xff,
    b: 0xff,
};
const BLACK: Rgb = Rgb { r: 0, g: 0, b: 0 };

const LIGHT_TERMINAL: TerminalPalette = TerminalPalette {
    foreground: BLACK,
    background: WHITE,
};
const DARK_TERMINAL: TerminalPalette = TerminalPalette {
    foreground: WHITE,
    background: BLACK,
};

fn with_theme(theme: Option<&str>) -> MarkdownConfig {
    let mut markdown = AppConfig::new_test().style.markdown;
    markdown.theme = theme.map(str::to_owned);
    markdown
}

#[test]
fn the_theme_follows_the_terminal_by_default() {
    let markdown = AppConfig::new_test().style.markdown;

    assert_eq!(theme_name(&markdown, Some(LIGHT_TERMINAL)), "gruvbox-light");
    assert_eq!(theme_name(&markdown, Some(DARK_TERMINAL)), "gruvbox-dark");
}

/// The shipped defaults of the pair match the themes JP falls back to, so a
/// misspelled name lands on the same theme as leaving the key out.
#[test]
fn the_default_pair_is_the_fallback_pair() {
    let markdown = AppConfig::new_test().style.markdown;

    assert_eq!(markdown.theme_light, theme::default_name(true));
    assert_eq!(markdown.theme_dark, theme::default_name(false));
}

#[test]
fn an_auto_theme_is_dark_when_the_terminal_colors_are_unknown() {
    assert_eq!(theme_name(&with_theme(Some("auto")), None), "gruvbox-dark");
}

#[test]
fn an_unknown_theme_is_treated_as_auto() {
    let mut markdown = with_theme(Some("Nrod"));
    markdown.theme_light = "Solarized (light)".to_owned();

    assert_eq!(
        theme_name(&markdown, Some(LIGHT_TERMINAL)),
        "Solarized (light)"
    );
}

#[test]
fn an_unset_theme_is_treated_as_auto() {
    assert_eq!(
        theme_name(&with_theme(None), Some(LIGHT_TERMINAL)),
        "gruvbox-light"
    );
}

/// A misspelled light theme must not put the dark default on a light terminal.
#[test]
fn an_unknown_scheme_theme_falls_back_to_the_default_for_that_scheme() {
    let mut markdown = with_theme(Some("auto"));
    markdown.theme_light = "Solarised (light)".to_owned();
    markdown.theme_dark = "Nrod".to_owned();

    assert_eq!(theme_name(&markdown, Some(LIGHT_TERMINAL)), "gruvbox-light");
    assert_eq!(theme_name(&markdown, Some(DARK_TERMINAL)), "gruvbox-dark");
}

#[test]
fn an_auto_theme_picks_the_configured_pair() {
    let mut markdown = with_theme(Some("auto"));
    markdown.theme_light = "Solarized (light)".to_owned();
    markdown.theme_dark = "Nord".to_owned();

    assert_eq!(
        theme_name(&markdown, Some(LIGHT_TERMINAL)),
        "Solarized (light)"
    );
    assert_eq!(theme_name(&markdown, Some(DARK_TERMINAL)), "Nord");
    assert_eq!(theme_name(&markdown, None), "Nord");
}

#[test]
fn a_named_theme_ignores_the_terminal_colors() {
    assert_eq!(
        theme_name(&with_theme(Some("Nord")), Some(LIGHT_TERMINAL)),
        "Nord"
    );
}

fn elements() -> ElementsConfig {
    AppConfig::new_test().style.markdown.elements
}

fn markdown(elements: ElementsConfig) -> MarkdownConfig {
    let mut markdown = AppConfig::new_test().style.markdown;
    markdown.elements = elements;
    markdown
}

fn fg(index: u8) -> Style {
    Style {
        fg: Some(MdColor::Ansi256(index).into()),
        ..Style::default()
    }
}

#[test]
fn hyperlinks_follow_the_terminal_unless_configured() {
    let with = |hyperlink: Option<Hyperlink>| {
        let mut elements = elements();
        elements.link.hyperlink = hyperlink;
        markdown(elements)
    };

    let recognized = HyperlinkSupport::Recognized;
    let unrecognized = HyperlinkSupport::Unrecognized;

    // Unset is `auto`.
    assert_eq!(hyperlinks(&with(None), recognized), Hyperlinks::ShowUrl);
    assert_eq!(hyperlinks(&with(None), unrecognized), Hyperlinks::Off);
    assert_eq!(
        hyperlinks(&with(Some(Hyperlink::Auto)), recognized),
        Hyperlinks::ShowUrl
    );
    assert_eq!(
        hyperlinks(&with(Some(Hyperlink::Auto)), unrecognized),
        Hyperlinks::Off
    );

    // An explicit setting overrides terminal detection.
    assert_eq!(
        hyperlinks(&with(Some(Hyperlink::Off)), recognized),
        Hyperlinks::Off
    );
    assert_eq!(
        hyperlinks(&with(Some(Hyperlink::Osc8Safe)), unrecognized),
        Hyperlinks::ShowUrl
    );
    assert_eq!(
        hyperlinks(&with(Some(Hyperlink::Osc8)), unrecognized),
        Hyperlinks::HideUrl
    );
}

#[test]
fn non_terminal_output_always_disables_hyperlinks() {
    let with = |hyperlink: Option<Hyperlink>| {
        let mut elements = elements();
        elements.link.hyperlink = hyperlink;
        markdown(elements)
    };

    for hyperlink in [
        None,
        Some(Hyperlink::Auto),
        Some(Hyperlink::Osc8Safe),
        Some(Hyperlink::Osc8),
    ] {
        assert_eq!(
            hyperlinks(&with(hyperlink), HyperlinkSupport::NotTerminal),
            Hyperlinks::Off,
            "{hyperlink:?}"
        );
    }
}

#[test]
fn nothing_configured_overrides_nothing() {
    let markdown = markdown(elements());

    assert_eq!(style_sheet(&markdown), MarkdownStyleSheet::default());
    assert_eq!(display_overrides(&markdown), DisplayOverrides::default());
}

#[test]
fn every_attribute_of_an_element_reaches_its_style() {
    let mut elements = elements();
    elements.math = ElementStyleConfig {
        fg: Some(Color::Ansi256(3).into()),
        bg: Some(Color::Rgb { r: 1, g: 2, b: 3 }.into()),
        intensity: Some(Intensity::Dim),
        italic: Some(true),
        underline: Some(false),
        strikethrough: Some(true),
    };

    assert_eq!(style_sheet(&markdown(elements)).math, Style {
        fg: Some(MdColor::Ansi256(3).into()),
        bg: Some(MdColor::Rgb { r: 1, g: 2, b: 3 }.into()),
        intensity: Some(MdIntensity::Dim),
        italic: Some(true),
        underline: Some(false),
        strikethrough: Some(true),
    });
}

#[test]
fn inherited_and_default_colors_reach_the_style() {
    let mut elements = elements();
    elements.strong.fg = Some(ElementColor::Inherit);
    elements.strong.bg = Some(ElementColor::Default);
    elements.strong.intensity = Some(Intensity::Inherit);
    elements.code_block.bg = Some(ElementColor::Inherit);

    let sheet = style_sheet(&markdown(elements));

    assert_eq!(sheet.strong, Style {
        fg: Some(MdElementColor::Inherit),
        bg: Some(MdElementColor::Default),
        intensity: Some(MdIntensity::Inherit),
        ..Style::default()
    });
    assert_eq!(sheet.code_block.background, Some(MdElementColor::Inherit));
}

#[test]
fn each_element_reaches_its_own_style() {
    // A different color per element, so one landing on another's style shows.
    let color = |index| Some(Color::Ansi256(index).into());
    let mut elements = elements();
    elements.heading.h1.fg = color(1);
    elements.heading.h6.fg = color(2);
    elements.heading_marker.h1.fg = color(3);
    elements.heading_marker.h6.fg = color(4);
    elements.bullet_marker.fg = color(5);
    elements.ordered_marker.fg = color(6);
    elements.task_checkbox.checked.fg = color(7);
    elements.task_checkbox.unchecked.fg = color(8);
    elements.strong.fg = color(9);
    elements.emph.fg = color(10);
    elements.underline.fg = color(11);
    elements.strikethrough.fg = color(12);
    elements.inline_code.fg = color(13);
    elements.math.fg = color(14);
    elements.code_block.bg = color(15);
    elements.code_block.label.fg = color(16);
    elements.blockquote.marker.fg = color(17);
    elements.blockquote.body.fg = color(18);
    elements.link.label.fg = color(19);
    elements.link.url.fg = color(20);
    elements.thematic_break.fg = color(21);
    elements.table.border.fg = color(22);
    elements.table.header.fg = color(23);
    elements.delimiter.fg = color(24);
    elements.table.stripe = Some(TableStripe::Off);
    elements.table.stripe_bg = color(25);
    elements.table.stripe_border.fg = color(26);

    assert_eq!(style_sheet(&markdown(elements)), MarkdownStyleSheet {
        heading: HeadingStyles {
            h1: fg(1),
            h6: fg(2),
            ..HeadingStyles::default()
        },
        heading_marker: HeadingStyles {
            h1: fg(3),
            h6: fg(4),
            ..HeadingStyles::default()
        },
        bullet_marker: fg(5),
        ordered_marker: fg(6),
        task_checkbox: TaskCheckboxStyles {
            checked: fg(7),
            unchecked: fg(8),
        },
        strong: fg(9),
        emph: fg(10),
        underline: fg(11),
        strikethrough: fg(12),
        inline_code: fg(13),
        math: fg(14),
        code_block: CodeBlockStyles {
            background: Some(MdColor::Ansi256(15).into()),
            label: fg(16),
        },
        blockquote: BlockquoteStyles {
            marker: fg(17),
            body: fg(18),
        },
        link: LinkStyles {
            label: fg(19),
            url: fg(20),
        },
        thematic_break: fg(21),
        delimiter: fg(24),
        table: TableStyles {
            border: fg(22),
            header: fg(23),
            stripe: Some(Stripe::Off),
            stripe_background: Some(MdColor::Ansi256(25).into()),
            stripe_border: fg(26),
        },
    });
}

#[test]
fn marker_text_and_displays_reach_the_display_overrides() {
    let mut elements = elements();
    elements.heading_marker.h1.text = Some("#".into());
    elements.heading_marker.h6.text = Some(String::new());
    elements.bullet_marker.text = Some("-".into());
    elements.blockquote.marker.text = Some(">".into());
    elements.task_checkbox.checked.text = Some("[x]".into());
    elements.task_checkbox.unchecked.text = Some("[ ]".into());
    elements.strong.display = Some(MarkdownDisplay::Source);
    elements.emph.display = Some(MarkdownDisplay::Rendered);
    elements.underline.display = Some(MarkdownDisplay::Source);
    elements.strikethrough.display = Some(MarkdownDisplay::Rendered);
    elements.inline_code.display = Some(MarkdownDisplay::Source);
    elements.code_block.display = Some(MarkdownDisplay::Rendered);
    elements.link.display = Some(MarkdownDisplay::Source);
    elements.table.display = Some(MarkdownDisplay::Rendered);

    assert_eq!(display_overrides(&markdown(elements)), DisplayOverrides {
        heading_marker: HeadingMarkers {
            h1: Some("#".into()),
            h6: Some(String::new()),
            ..HeadingMarkers::default()
        },
        bullet_marker: Some("-".into()),
        quote_marker: Some(">".into()),
        checked: Some("[x]".into()),
        unchecked: Some("[ ]".into()),
        strong: Some(DisplayMode::Source),
        emph: Some(DisplayMode::Rendered),
        underline: Some(DisplayMode::Source),
        strikethrough: Some(DisplayMode::Rendered),
        inline_code: Some(DisplayMode::Source),
        code_block: Some(DisplayMode::Rendered),
        link: Some(DisplayMode::Source),
        table: Some(DisplayMode::Rendered),
    });
}
