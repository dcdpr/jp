use super::*;

fn markup(mode: DisplayMode) -> Markup {
    Markup::resolve(mode, &DisplayOverrides::default())
}

#[test]
fn source_writes_the_characters_of_markdown() {
    let markup = markup(DisplayMode::Source);

    assert_eq!(markup.heading_markers, [
        "#", "##", "###", "####", "#####", "######"
    ]);
    assert_eq!(markup.bullet_marker, "-");
    assert_eq!(markup.quote_marker, ">");
    assert_eq!(markup.checked, None);
    assert_eq!(markup.unchecked, None);
    assert!(!markup.checkbox_replaces_bullet);
    assert_eq!(markup.strong, DisplayMode::Source);
    assert_eq!(markup.table, DisplayMode::Source);
}

#[test]
fn rendered_drops_the_top_level_heading_marker_and_keeps_the_rest() {
    let markup = markup(DisplayMode::Rendered);

    assert_eq!(markup.heading_markers, [
        "", "##", "###", "####", "#####", "######"
    ]);
    assert_eq!(markup.bullet_marker, "•");
    assert_eq!(markup.quote_marker, "│");
    assert_eq!(markup.checked.as_deref(), Some("☑"));
    assert_eq!(markup.unchecked.as_deref(), Some("☐"));
    assert!(markup.checkbox_replaces_bullet);
    assert_eq!(markup.strong, DisplayMode::Rendered);
    assert_eq!(markup.table, DisplayMode::Rendered);
}

#[test]
fn an_override_changes_one_element_and_leaves_the_rest() {
    let overrides = DisplayOverrides {
        heading_marker: HeadingMarkers {
            h1: Some("#".into()),
            h2: Some(String::new()),
            ..HeadingMarkers::default()
        },
        bullet_marker: Some("-".into()),
        unchecked: Some("[ ]".into()),
        inline_code: Some(DisplayMode::Source),
        ..DisplayOverrides::default()
    };

    let markup = Markup::resolve(DisplayMode::Rendered, &overrides);

    assert_eq!(markup.heading_markers, [
        "#", "", "###", "####", "#####", "######"
    ]);
    assert_eq!(markup.bullet_marker, "-");
    assert_eq!(markup.quote_marker, "│");
    assert_eq!(markup.unchecked.as_deref(), Some("[ ]"));
    assert_eq!(markup.checked.as_deref(), Some("☑"));
    assert_eq!(markup.inline_code, DisplayMode::Source);
    assert_eq!(markup.code_block, DisplayMode::Rendered);
}

#[test]
fn a_marker_loses_its_control_characters() {
    let overrides = DisplayOverrides {
        bullet_marker: Some("\x1b[31m*\n".into()),
        ..DisplayOverrides::default()
    };

    let markup = Markup::resolve(DisplayMode::Source, &overrides);

    assert_eq!(markup.bullet_marker, "[31m*");
}

#[test]
fn a_heading_level_outside_the_range_takes_the_nearest_marker() {
    let markup = markup(DisplayMode::Source);

    assert_eq!(markup.heading_marker(0), "#");
    assert_eq!(markup.heading_marker(3), "###");
    assert_eq!(markup.heading_marker(9), "######");
}

#[test]
fn an_empty_marker_takes_no_space() {
    assert_eq!(spaced("-"), "- ");
    assert_eq!(spaced(""), "");
}
