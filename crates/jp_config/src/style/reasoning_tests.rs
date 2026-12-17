use indoc::indoc;
use schematic::PartialConfig as _;

use super::*;
use crate::{AppConfig, PartialAppConfig, style::window_rows::RowCount};

#[test]
fn the_background_follows_the_terminal_by_default() {
    let p = PartialReasoningConfig::default_values(&())
        .unwrap()
        .unwrap();

    assert_eq!(p.background, Some(ReasoningBackground::Auto));
}

#[test]
fn the_background_parses_from_toml() {
    let parse = |value: &str| {
        let p: PartialAppConfig =
            toml::from_str(&format!("[style.reasoning]\nbackground = {value}")).unwrap();
        p.style.reasoning.background
    };

    assert_eq!(parse(r#""auto""#), Some(ReasoningBackground::Auto));
    assert_eq!(parse(r#""none""#), Some(ReasoningBackground::None));
    assert_eq!(
        parse("236"),
        Some(ReasoningBackground::Color(Color::Ansi256(236)))
    );
    assert_eq!(
        parse(r##""#1d2021""##),
        Some(ReasoningBackground::Color(Color::Rgb {
            r: 0x1d,
            g: 0x20,
            b: 0x21,
        }))
    );
}

#[test]
fn an_unknown_background_is_rejected() {
    let result = toml::from_str::<PartialAppConfig>(indoc! {r#"
        [style.reasoning]
        background = "dimmer"
    "#});

    assert!(result.is_err());
}

#[test]
fn assign_background_via_cli() {
    let mut p = PartialReasoningConfig::default();

    let kv = KvAssignment::try_from_cli("background", "none").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.background, Some(ReasoningBackground::None));

    let kv = KvAssignment::try_from_cli("background", "auto").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.background, Some(ReasoningBackground::Auto));

    let kv = KvAssignment::try_from_cli("background:", "236").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(
        p.background,
        Some(ReasoningBackground::Color(Color::Ansi256(236)))
    );
}

/// A conversation stores its config as JSON, so each spelling has to survive
/// being written out and read back.
#[test]
fn the_background_round_trips_through_json() {
    let cases = [
        (ReasoningBackground::Auto, r#""auto""#),
        (ReasoningBackground::None, r#""none""#),
        (ReasoningBackground::Color(Color::Ansi256(236)), "236"),
        (
            ReasoningBackground::Color(Color::Rgb {
                r: 0x1d,
                g: 0x20,
                b: 0x21,
            }),
            r##""#1d2021""##,
        ),
    ];

    for (background, json) in cases {
        assert_eq!(serde_json::to_string(&background).unwrap(), json);
        assert_eq!(
            serde_json::from_str::<ReasoningBackground>(json).unwrap(),
            background
        );
    }
}

#[test]
fn the_window_is_off_by_default_and_shows_a_timer() {
    let p = PartialReasoningWindowConfig::default_values(&())
        .unwrap()
        .unwrap();

    assert_eq!(p.rows, Some(WindowRows::Off));
    assert_eq!(p.timer, Some(true));
}

#[test]
fn the_window_section_parses_from_toml() {
    let p: PartialAppConfig = toml::from_str(indoc! {"
        [style.reasoning.window]
        rows = 8
        timer = false
    "})
    .unwrap();

    assert_eq!(
        p.style.reasoning.window.rows,
        Some(WindowRows::Fixed(RowCount { rows: 8 }))
    );
    assert_eq!(p.style.reasoning.window.timer, Some(false));
}

#[test]
fn assign_window_fields_via_cli() {
    let mut p = PartialReasoningConfig::default();

    let kv = KvAssignment::try_from_cli("window.rows", "8").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.window.rows, Some(WindowRows::Fixed(RowCount { rows: 8 })));

    let kv = KvAssignment::try_from_cli("window.rows", "true").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.window.rows, Some(WindowRows::Auto));

    let kv = KvAssignment::try_from_cli("window.rows", "false").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.window.rows, Some(WindowRows::Off));

    let kv = KvAssignment::try_from_cli("window.timer", "false").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.window.timer, Some(false));
}

/// `--cfg style.reasoning.window.rows:=4` hands over JSON rather than a string,
/// and the advertised spellings must not depend on which syntax typed them.
#[test]
fn assign_window_rows_as_json() {
    let mut p = PartialReasoningConfig::default();

    let kv = KvAssignment::try_from_cli("window.rows:", "4").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.window.rows, Some(WindowRows::Fixed(RowCount { rows: 4 })));

    let kv = KvAssignment::try_from_cli("window.rows:", "false").unwrap();
    p.assign_strict(kv).unwrap();
    assert_eq!(p.window.rows, Some(WindowRows::Off));
}

/// A conversation records what changed between two configs, so a new window
/// size has to be recorded without the rest of the reasoning style.
#[test]
fn a_window_change_is_the_whole_delta() {
    let prev = AppConfig::new_test().style.reasoning.to_partial();
    let mut next = prev.clone();
    next.window.rows = Some(WindowRows::Fixed(RowCount { rows: 8 }));

    assert_eq!(prev.delta(next), PartialReasoningConfig {
        window: PartialReasoningWindowConfig {
            rows: Some(WindowRows::Fixed(RowCount { rows: 8 })),
            timer: None,
        },
        ..Default::default()
    });
}

#[test]
fn filling_keeps_a_set_window_field_and_fills_the_other() {
    let partial = PartialReasoningConfig {
        window: PartialReasoningWindowConfig {
            rows: Some(WindowRows::Auto),
            timer: None,
        },
        ..Default::default()
    };
    let defaults = PartialReasoningConfig::default_values(&())
        .unwrap()
        .unwrap();

    let filled = partial.fill_from(defaults);

    assert_eq!(filled.window.rows, Some(WindowRows::Auto));
    assert_eq!(filled.window.timer, Some(true));
}

#[test]
fn a_resolved_window_survives_the_trip_back_to_a_partial() {
    let mut config = AppConfig::new_test().style.reasoning;
    config.window.rows = WindowRows::Fixed(RowCount { rows: 8 });
    config.window.timer = false;

    let partial = config.to_partial();

    assert_eq!(
        partial.window.rows,
        Some(WindowRows::Fixed(RowCount { rows: 8 }))
    );
    assert_eq!(partial.window.timer, Some(false));
}
