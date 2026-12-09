use jp_config::{AppConfig, style::markdown::elements::ElementsConfig};

use super::*;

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

    // An explicit choice holds whatever the terminal is detected as.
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
fn output_that_is_not_a_terminal_has_no_hyperlinks_whatever_is_configured() {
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
