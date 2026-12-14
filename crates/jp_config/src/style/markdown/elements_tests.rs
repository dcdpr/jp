use super::*;
use crate::{AppConfig, PartialAppConfig, assignment::KvAssignment, types::color::Color};

/// A partial config with each `(key, value)` assigned under
/// `style.markdown.elements`, as `--cfg` does it.
fn assigned(pairs: &[(&str, &str)]) -> PartialElementsConfig {
    let mut partial = PartialAppConfig::default();
    for (key, value) in pairs {
        let key = format!("style.markdown.elements.{key}");
        let kv = KvAssignment::try_from_cli(&key, value).unwrap();
        partial.assign_strict(kv).unwrap();
    }

    partial.style.markdown.elements
}

/// Whether `--cfg style.markdown.elements.<key>=<value>` is accepted.
fn accepts(key: &str, value: &str) -> bool {
    let key = format!("style.markdown.elements.{key}");
    let kv = KvAssignment::try_from_cli(&key, value).unwrap();

    PartialAppConfig::default().assign_strict(kv).is_ok()
}

#[test]
fn no_element_is_configured_by_default() {
    let elements = AppConfig::new_test().style.markdown.elements;

    assert_eq!(elements.to_partial(), PartialElementsConfig::default());
    assert_eq!(elements.bullet_marker.text, None);
    assert_eq!(elements.inline_code.display, None);
    assert_eq!(elements.heading.h1.fg, None);
}

#[test]
fn colors_and_text_attributes_are_assigned_from_the_command_line() {
    let elements = assigned(&[
        ("heading.h1.fg", "red"),
        ("heading.h1.bg", "#3c3836"),
        ("heading.h1.intensity", "normal"),
        ("strong.italic", "true"),
        ("link.label.underline", "false"),
        ("table.border.strikethrough", "true"),
        ("blockquote.marker.intensity", "dim"),
        ("task_checkbox.checked.fg", "2"),
    ]);

    assert_eq!(elements.heading.h1.fg, Some(Color::Ansi256(1).into()));
    assert_eq!(
        elements.heading.h1.bg,
        Some(ElementColor::Color(Color::Rgb {
            r: 0x3c,
            g: 0x38,
            b: 0x36,
        }))
    );
    assert_eq!(elements.heading.h1.intensity, Some(Intensity::Normal));
    assert_eq!(elements.strong.italic, Some(true));
    assert_eq!(elements.link.label.underline, Some(false));
    assert_eq!(elements.table.border.strikethrough, Some(true));
    assert_eq!(elements.blockquote.marker.intensity, Some(Intensity::Dim));
    assert_eq!(
        elements.task_checkbox.checked.fg,
        Some(Color::Ansi256(2).into())
    );
}

#[test]
fn a_color_or_an_intensity_can_be_that_of_the_surrounding_text() {
    let elements = assigned(&[
        ("heading.h1.fg", "inherit"),
        ("heading.h1.intensity", "inherit"),
        ("inline_code.bg", "inherit"),
        ("code_block.bg", "inherit"),
        ("blockquote.marker.fg", "inherit"),
    ]);

    assert_eq!(elements.heading.h1.fg, Some(ElementColor::Inherit));
    assert_eq!(elements.heading.h1.intensity, Some(Intensity::Inherit));
    assert_eq!(elements.inline_code.bg, Some(ElementColor::Inherit));
    assert_eq!(elements.code_block.bg, Some(ElementColor::Inherit));
    assert_eq!(elements.blockquote.marker.fg, Some(ElementColor::Inherit));
}

#[test]
fn a_color_can_be_the_terminals_own() {
    let elements = assigned(&[("strong.fg", "default"), ("inline_code.bg", "default")]);

    assert_eq!(elements.strong.fg, Some(ElementColor::Default));
    assert_eq!(elements.inline_code.bg, Some(ElementColor::Default));

    // The terminal has no intensity of its own to return to.
    assert!(!accepts("strong.intensity", "default"));
}

#[test]
fn inherited_and_default_colors_are_read_from_toml_and_written_back() {
    let toml = r#"[style.markdown.elements.heading.h1]
fg = "inherit"
bg = "default"
intensity = "inherit"
"#;
    let parsed: PartialAppConfig = toml::from_str(toml).unwrap();
    let heading = &parsed.style.markdown.elements.heading.h1;

    assert_eq!(heading.fg, Some(ElementColor::Inherit));
    assert_eq!(heading.bg, Some(ElementColor::Default));
    assert_eq!(heading.intensity, Some(Intensity::Inherit));
    assert_eq!(
        toml::to_string(heading).unwrap(),
        "fg = \"inherit\"\nbg = \"default\"\nintensity = \"inherit\"\n"
    );
}

#[test]
fn marker_text_is_assigned_from_the_command_line() {
    let elements = assigned(&[
        ("bullet_marker.text", "-"),
        ("heading_marker.h1.text", "#"),
        ("heading_marker.h2.text", ""),
        ("blockquote.marker.text", ">"),
        ("task_checkbox.checked.text", "✔"),
        ("task_checkbox.unchecked.text", "[ ]"),
    ]);

    assert_eq!(elements.bullet_marker.text.as_deref(), Some("-"));
    assert_eq!(elements.heading_marker.h1.text.as_deref(), Some("#"));
    assert_eq!(elements.heading_marker.h2.text.as_deref(), Some(""));
    assert_eq!(elements.blockquote.marker.text.as_deref(), Some(">"));
    assert_eq!(elements.task_checkbox.checked.text.as_deref(), Some("✔"));
    assert_eq!(
        elements.task_checkbox.unchecked.text.as_deref(),
        Some("[ ]")
    );
}

#[test]
fn display_is_assigned_per_element_from_the_command_line() {
    let elements = assigned(&[
        ("strong.display", "source"),
        ("inline_code.display", "source"),
        ("code_block.display", "rendered"),
        ("link.display", "source"),
        ("table.display", "source"),
    ]);

    assert_eq!(elements.strong.display, Some(MarkdownDisplay::Source));
    assert_eq!(elements.inline_code.display, Some(MarkdownDisplay::Source));
    assert_eq!(elements.code_block.display, Some(MarkdownDisplay::Rendered));
    assert_eq!(elements.link.display, Some(MarkdownDisplay::Source));
    assert_eq!(elements.table.display, Some(MarkdownDisplay::Source));
    assert_eq!(elements.emph.display, None);
}

#[test]
fn table_stripes_are_assigned_from_the_command_line_and_read_from_toml() {
    let elements = assigned(&[
        ("table.stripe", "always"),
        ("table.stripe_bg", "inherit"),
        ("table.stripe_border.fg", "cyan"),
    ]);

    assert_eq!(elements.table.stripe, Some(TableStripe::Always));
    assert_eq!(elements.table.stripe_bg, Some(ElementColor::Inherit));
    assert_eq!(
        elements.table.stripe_border.fg,
        Some(Color::Ansi256(6).into())
    );
    assert!(!accepts("table.stripe", "sometimes"));

    let parsed: PartialAppConfig = toml::from_str(
        r#"
        [style.markdown.elements.table]
        stripe = "off"
        stripe_bg = 236
        stripe_border = { intensity = "normal" }
        "#,
    )
    .unwrap();
    let table = &parsed.style.markdown.elements.table;

    assert_eq!(table.stripe, Some(TableStripe::Off));
    assert_eq!(table.stripe_bg, Some(Color::Ansi256(236).into()));
    assert_eq!(table.stripe_border.intensity, Some(Intensity::Normal));
}

#[test]
fn link_hyperlinks_are_assigned_from_the_command_line_and_read_from_toml() {
    assert_eq!(
        assigned(&[("link.hyperlink", "osc8-safe")]).link.hyperlink,
        Some(Hyperlink::Osc8Safe)
    );
    assert_eq!(
        assigned(&[("link.hyperlink", "osc8")]).link.hyperlink,
        Some(Hyperlink::Osc8)
    );
    assert_eq!(
        assigned(&[("link.hyperlink", "auto")]).link.hyperlink,
        Some(Hyperlink::Auto)
    );
    assert!(!accepts("link.hyperlink", "osc8_safe"));

    let parsed: PartialAppConfig = toml::from_str(
        r#"
        [style.markdown.elements.link]
        hyperlink = "off"
        "#,
    )
    .unwrap();
    let link = &parsed.style.markdown.elements.link;

    assert_eq!(link.hyperlink, Some(Hyperlink::Off));
    assert_eq!(toml::to_string(link).unwrap(), "hyperlink = \"off\"\n");
}

#[test]
fn elements_are_read_from_toml() {
    let parsed: PartialAppConfig = toml::from_str(
        r##"
        [style.markdown.elements.heading.h2]
        fg = "cyan"
        intensity = "bold"

        [style.markdown.elements.bullet_marker]
        text = "-"
        fg = 244

        [style.markdown.elements.inline_code]
        display = "source"
        italic = true

        [style.markdown.elements.code_block]
        display = "rendered"
        bg = "#333333"

        [style.markdown.elements.code_block.label]
        intensity = "dim"

        [style.markdown.elements.table]
        display = "source"

        [style.markdown.elements.table.header]
        underline = true
        "##,
    )
    .unwrap();
    let elements = parsed.style.markdown.elements;

    assert_eq!(elements.heading.h2.fg, Some(Color::Ansi256(6).into()));
    assert_eq!(elements.heading.h2.intensity, Some(Intensity::Bold));
    assert_eq!(elements.bullet_marker.text.as_deref(), Some("-"));
    assert_eq!(elements.bullet_marker.fg, Some(Color::Ansi256(244).into()));
    assert_eq!(elements.inline_code.display, Some(MarkdownDisplay::Source));
    assert_eq!(elements.inline_code.italic, Some(true));
    assert_eq!(elements.code_block.display, Some(MarkdownDisplay::Rendered));
    assert_eq!(
        elements.code_block.bg,
        Some(ElementColor::Color(Color::Rgb {
            r: 0x33,
            g: 0x33,
            b: 0x33,
        }))
    );
    assert_eq!(elements.code_block.label.intensity, Some(Intensity::Dim));
    assert_eq!(elements.table.display, Some(MarkdownDisplay::Source));
    assert_eq!(elements.table.header.underline, Some(true));
}

#[test]
fn an_element_takes_only_its_own_keys() {
    // A key that would do nothing for the element is an error, and never a
    // setting that is silently ignored.
    assert!(!accepts("strong.text", "x"));
    assert!(!accepts("bullet_marker.display", "source"));
    assert!(!accepts("ordered_marker.text", "x"));
    assert!(!accepts("math.display", "source"));
    assert!(!accepts("code_block.fg", "red"));
    assert!(!accepts("link.fg", "red"));
    assert!(!accepts("table.text", "x"));
    assert!(!accepts("heading.h7.fg", "red"));
    assert!(!accepts("paragraph.fg", "red"));

    assert!(accepts("strong.display", "source"));
    assert!(accepts("bullet_marker.text", "x"));
    assert!(accepts("code_block.bg", "red"));
    assert!(accepts("heading.h6.fg", "red"));
}

#[test]
fn a_value_outside_the_accepted_ones_is_rejected() {
    assert!(!accepts("strong.intensity", "heavy"));
    assert!(!accepts("strong.display", "pretty"));
    assert!(!accepts("strong.italic", "sometimes"));
    assert!(!accepts("strong.fg", "not-a-color"));
}

/// An attribute an element does not take is not a field of that element, so a
/// file writing one is read without it and the schema walk reports the key.
#[test]
fn an_attribute_an_element_does_not_take_is_unknown_in_a_file() {
    let toml = r#"
        [style.markdown.elements.strong]
        text = "x"
    "#;

    let partial = toml::from_str::<PartialAppConfig>(toml).unwrap();
    assert_eq!(
        partial.style.markdown.elements,
        PartialElementsConfig::default()
    );

    let unknown = crate::unknown::unknown_keys(&toml::from_str(toml).unwrap());
    let paths: Vec<_> = unknown.iter().map(|key| key.join(".")).collect();

    assert_eq!(paths, ["style.markdown.elements.strong.text"]);
}

#[test]
fn a_whole_element_is_assigned_from_a_json_object() {
    let mut partial = PartialAppConfig::default();
    let kv = KvAssignment::try_from_cli(
        "style.markdown.elements.bullet_marker:",
        r#"{"text": "-", "intensity": "bold"}"#,
    )
    .unwrap();
    partial.assign_strict(kv).unwrap();

    let marker = partial.style.markdown.elements.bullet_marker;
    assert_eq!(marker.text.as_deref(), Some("-"));
    assert_eq!(marker.intensity, Some(Intensity::Bold));
}

#[test]
fn a_cleared_key_is_reported_by_the_delta() {
    let prev = assigned(&[
        ("bullet_marker.text", "-"),
        ("inline_code.display", "source"),
        ("heading.h1.fg", "red"),
    ]);
    let next = assigned(&[("heading.h1.fg", "blue")]);

    let mut unsets = Vec::new();
    let delta = prev.delta_with_unsets(next, "style.markdown.elements", &mut unsets);

    assert_eq!(unsets, [
        "style.markdown.elements.bullet_marker.text",
        "style.markdown.elements.inline_code.display",
    ]);
    assert_eq!(delta.heading.h1.fg, Some(Color::Ansi256(4).into()));
    assert_eq!(delta.bullet_marker.text, None);
}

#[test]
fn an_unset_key_is_filled_from_the_defaults() {
    let defaults = assigned(&[("bullet_marker.text", "-"), ("strong.fg", "red")]);
    let filled = assigned(&[("bullet_marker.text", "*")]).fill_from(defaults);

    assert_eq!(filled.bullet_marker.text.as_deref(), Some("*"));
    assert_eq!(filled.strong.fg, Some(Color::Ansi256(1).into()));
}

#[test]
fn a_marker_and_a_span_hand_out_their_colors_and_text_attributes() {
    let marker = MarkerStyleConfig {
        text: Some("-".into()),
        fg: Some(Color::Ansi256(1).into()),
        bg: Some(Color::Ansi256(2).into()),
        intensity: Some(Intensity::Dim),
        italic: Some(true),
        underline: Some(false),
        strikethrough: Some(true),
    };
    let span = SpanStyleConfig {
        display: Some(MarkdownDisplay::Source),
        fg: Some(Color::Ansi256(1).into()),
        bg: Some(Color::Ansi256(2).into()),
        intensity: Some(Intensity::Dim),
        italic: Some(true),
        underline: Some(false),
        strikethrough: Some(true),
    };
    let style = ElementStyleConfig {
        fg: Some(Color::Ansi256(1).into()),
        bg: Some(Color::Ansi256(2).into()),
        intensity: Some(Intensity::Dim),
        italic: Some(true),
        underline: Some(false),
        strikethrough: Some(true),
    };

    assert_eq!(marker.style(), style);
    assert_eq!(span.style(), style);
}
