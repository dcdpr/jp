use serde_json::from_str;

use super::*;
use crate::{
    AppConfig, PartialAppConfig, assignment::KvAssignment, style::markdown::MarkdownDisplay,
    types::color::Color,
};

#[test]
fn test_link_style_deserialization() {
    assert_eq!(from_str::<LinkStyle>("false").unwrap(), LinkStyle::Off);
    assert_eq!(from_str::<LinkStyle>("true").unwrap(), LinkStyle::Full);
    assert_eq!(from_str::<LinkStyle>("\"off\"").unwrap(), LinkStyle::Off);
    assert_eq!(from_str::<LinkStyle>("\"full\"").unwrap(), LinkStyle::Full);
    assert_eq!(from_str::<LinkStyle>("\"osc8\"").unwrap(), LinkStyle::Osc8);
}

#[test]
fn link_style_reads_true_and_false_written_as_strings() {
    // `--cfg KEY=false` hands the value over as a string, and so does a config
    // file that quotes it.
    assert_eq!("true".parse::<LinkStyle>().unwrap(), LinkStyle::Full);
    assert_eq!("false".parse::<LinkStyle>().unwrap(), LinkStyle::Off);
    assert_eq!(from_str::<LinkStyle>(r#""true""#).unwrap(), LinkStyle::Full);
    assert_eq!(from_str::<LinkStyle>(r#""false""#).unwrap(), LinkStyle::Off);
}

#[test]
fn a_boolean_link_style_is_written_as_the_style_it_names() {
    let off = from_str::<LinkStyle>("false").unwrap();

    assert_eq!(serde_json::to_string(&off).unwrap(), r#""off""#);
}

#[test]
fn code_links_can_be_set_to_a_boolean_with_cfg() {
    // `KEY=false` arrives as a string and `KEY:=true` as JSON; both spellings
    // mean the same thing.
    let mut partial = PartialAppConfig::default();

    partial
        .assign_strict(KvAssignment::try_from_cli("style.code.file_link", "false").unwrap())
        .unwrap();
    partial
        .assign_strict(KvAssignment::try_from_cli("style.code.copy_link:", "true").unwrap())
        .unwrap();

    assert_eq!(partial.style.code.file_link, Some(LinkStyle::Off));
    assert_eq!(partial.style.code.copy_link, Some(LinkStyle::Full));
}

#[test]
fn code_links_can_be_set_to_a_boolean_from_the_environment() {
    // `JP_CFG_STYLE_CODE_FILE_LINK=false`, as `from_envs` hands it over.
    let mut partial = PartialAppConfig::default();

    partial
        .assign_strict(KvAssignment::try_from_env("style_code_file_link", "false").unwrap())
        .unwrap();

    assert_eq!(partial.style.code.file_link, Some(LinkStyle::Off));
}

#[test]
fn sanitize_defaults_to_strip() {
    assert_eq!(AppConfig::new_test().style.sanitize, Sanitization::Strip);
}

#[test]
fn sanitize_is_read_from_the_style_table() {
    let partial: PartialAppConfig = toml::from_str("[style]\nsanitize = \"visualize\"\n").unwrap();

    assert_eq!(partial.style.sanitize, Some(Sanitization::Visualize));
}

#[test]
fn sanitize_accepts_strip_visualize_and_off() {
    assert_eq!(
        from_str::<Sanitization>(r#""strip""#).unwrap(),
        Sanitization::Strip
    );
    assert_eq!(
        from_str::<Sanitization>(r#""visualize""#).unwrap(),
        Sanitization::Visualize
    );
    assert_eq!(
        from_str::<Sanitization>(r#""off""#).unwrap(),
        Sanitization::Off
    );
}

#[test]
fn sanitize_accepts_true_for_strip_and_false_for_off() {
    assert_eq!(
        from_str::<Sanitization>("true").unwrap(),
        Sanitization::Strip
    );
    assert_eq!(
        from_str::<Sanitization>("false").unwrap(),
        Sanitization::Off
    );
    assert_eq!(
        from_str::<Sanitization>(r#""true""#).unwrap(),
        Sanitization::Strip
    );
    assert_eq!(
        from_str::<Sanitization>(r#""false""#).unwrap(),
        Sanitization::Off
    );
}

#[test]
fn sanitize_reads_a_boolean_from_the_style_table() {
    let partial: PartialAppConfig = toml::from_str("[style]\nsanitize = false\n").unwrap();

    assert_eq!(partial.style.sanitize, Some(Sanitization::Off));
}

#[test]
fn sanitize_rejects_anything_else() {
    assert!(from_str::<Sanitization>(r#""none""#).is_err());
    assert!(from_str::<Sanitization>("0").is_err());
}

#[test]
fn a_boolean_sanitize_is_written_as_the_mode_it_names() {
    // A conversation stores the mode, so a stored `false` reads back as `off`
    // whichever spelling set it.
    let off = from_str::<Sanitization>("false").unwrap();

    assert_eq!(serde_json::to_string(&off).unwrap(), r#""off""#);
}

#[test]
fn sanitize_is_written_as_its_name() {
    // A conversation stores its config changes in this form.
    assert_eq!(
        serde_json::to_string(&Sanitization::Visualize).unwrap(),
        r#""visualize""#
    );
}

#[test]
fn sanitize_can_be_set_with_cfg() {
    // `JP_CFG_STYLE_SANITIZE` goes through the same assignment.
    let mut partial = PartialAppConfig::default();

    partial
        .assign_strict(KvAssignment::try_from_cli("style.sanitize", "off").unwrap())
        .unwrap();

    assert_eq!(partial.style.sanitize, Some(Sanitization::Off));
}

#[test]
fn sanitize_can_be_set_to_a_boolean_with_cfg() {
    // `KEY=false` arrives as a string and `KEY:=false` as JSON; both spellings
    // mean the same thing.
    let mut partial = PartialAppConfig::default();

    partial
        .assign_strict(KvAssignment::try_from_cli("style.sanitize", "false").unwrap())
        .unwrap();
    assert_eq!(partial.style.sanitize, Some(Sanitization::Off));

    partial
        .assign_strict(KvAssignment::try_from_cli("style.sanitize:", "true").unwrap())
        .unwrap();
    assert_eq!(partial.style.sanitize, Some(Sanitization::Strip));
}

#[test]
fn sanitize_can_be_set_to_a_boolean_from_the_environment() {
    // `JP_CFG_STYLE_SANITIZE=false`, as `from_envs` hands it over.
    let mut partial = PartialAppConfig::default();

    partial
        .assign_strict(KvAssignment::try_from_env("style_sanitize", "false").unwrap())
        .unwrap();

    assert_eq!(partial.style.sanitize, Some(Sanitization::Off));
}

#[test]
fn sanitize_refuses_an_unknown_value_from_cfg() {
    let mut partial = PartialAppConfig::default();

    let result =
        partial.assign_strict(KvAssignment::try_from_cli("style.sanitize", "none").unwrap());

    assert!(result.is_err());
    assert_eq!(partial.style.sanitize, None);
}

#[test]
fn a_changed_sanitize_is_recorded_in_the_delta() {
    let prev = AppConfig::new_test();
    let mut next = prev.clone();
    next.style.sanitize = Sanitization::Visualize;

    let changed = prev.to_partial().delta(next.to_partial());
    let unchanged = prev.to_partial().delta(prev.to_partial());

    assert_eq!(changed.style.sanitize, Some(Sanitization::Visualize));
    assert_eq!(unchanged.style.sanitize, None);
}

#[test]
fn an_unset_sanitize_is_filled_from_the_defaults() {
    let defaults = PartialStyleConfig {
        sanitize: Some(Sanitization::Off),
        ..PartialStyleConfig::default()
    };

    let unset = PartialStyleConfig::default().fill_from(defaults.clone());
    let set = PartialStyleConfig {
        sanitize: Some(Sanitization::Visualize),
        ..PartialStyleConfig::default()
    }
    .fill_from(defaults);

    assert_eq!(unset.sanitize, Some(Sanitization::Off));
    assert_eq!(set.sanitize, Some(Sanitization::Visualize));
}

#[test]
fn markdown_display_is_source_unless_configured() {
    assert_eq!(
        AppConfig::new_test().style.markdown.display,
        MarkdownDisplay::Source
    );
}

#[test]
fn markdown_display_is_assigned_from_the_command_line_and_from_toml() {
    let mut partial = PartialAppConfig::default();

    let kv = KvAssignment::try_from_cli("style.markdown.display", "source").unwrap();
    partial.assign_strict(kv).unwrap();
    assert_eq!(
        partial.style.markdown.display,
        Some(MarkdownDisplay::Source)
    );

    let parsed: PartialAppConfig = toml::from_str(
        r#"
        [style.markdown]
        display = "rendered"
        "#,
    )
    .unwrap();
    assert_eq!(
        parsed.style.markdown.display,
        Some(MarkdownDisplay::Rendered)
    );
}

#[test]
fn markdown_display_rejects_an_unknown_value() {
    let mut partial = PartialAppConfig::default();

    let kv = KvAssignment::try_from_cli("style.markdown.display", "pretty").unwrap();

    assert!(partial.assign_strict(kv).is_err());
    assert_eq!(partial.style.markdown.display, None);
}

#[test]
fn test_markdown_elements_math_assign_and_toml() {
    let mut partial = PartialAppConfig::default();

    let kv = KvAssignment::try_from_cli("style.markdown.elements.math.fg", "yellow").unwrap();
    partial.assign_strict(kv).unwrap();
    assert_eq!(
        partial.style.markdown.elements.math.fg,
        Some(Color::Ansi256(3).into())
    );

    let kv = KvAssignment::try_from_cli("style.markdown.elements.math.bg", "236").unwrap();
    partial.assign_strict(kv).unwrap();
    assert_eq!(
        partial.style.markdown.elements.math.bg,
        Some(Color::Ansi256(236).into())
    );

    let parsed: PartialAppConfig = toml::from_str(
        r##"
        [style.markdown.elements.math]
        fg = "yellow"
        bg = "#3c3836"
        "##,
    )
    .unwrap();
    assert_eq!(
        parsed.style.markdown.elements.math.fg,
        Some(Color::Ansi256(3).into())
    );
    assert_eq!(
        parsed.style.markdown.elements.math.bg,
        Some(
            Color::Rgb {
                r: 0x3c,
                g: 0x38,
                b: 0x36,
            }
            .into()
        )
    );
}

#[test]
fn the_removed_inline_code_background_key_is_unknown() {
    // `style.inline_code.background` was replaced by
    // `style.markdown.elements.inline_code.bg`. Only stored conversations still
    // carry the old key, and those are migrated when they are read.
    let kv = KvAssignment::try_from_cli("style.inline_code.background", "240").unwrap();
    assert!(PartialAppConfig::default().assign_strict(kv).is_err());

    let toml = r"
        [style.inline_code]
        background = 240
    ";
    let partial = toml::from_str::<PartialAppConfig>(toml).unwrap();
    assert_eq!(partial, PartialAppConfig::default());

    let unknown = crate::unknown::unknown_keys(&toml::from_str(toml).unwrap());
    let paths: Vec<_> = unknown.iter().map(|key| key.join(".")).collect();

    assert_eq!(paths, ["style.inline_code"]);
}
