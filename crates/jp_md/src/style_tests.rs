use super::*;

#[test]
fn overlay_replaces_only_the_attributes_the_override_sets() {
    let base = Style {
        fg: Some(Color::Ansi256(4)),
        intensity: Some(Intensity::Bold),
        ..Style::default()
    };
    let over = Style {
        fg: Some(Color::Ansi256(1)),
        italic: Some(true),
        ..Style::default()
    };

    assert_eq!(base.overlay(over), Style {
        fg: Some(Color::Ansi256(1)),
        intensity: Some(Intensity::Bold),
        italic: Some(true),
        ..Style::default()
    });
}

#[test]
fn intensity_sets_bold_and_dim_as_one_attribute() {
    let mut state = AnsiState {
        bold: true,
        ..AnsiState::default()
    };

    Style {
        intensity: Some(Intensity::Dim),
        ..Style::default()
    }
    .apply(&mut state);
    assert!(state.dim);
    assert!(!state.bold);

    Style {
        intensity: Some(Intensity::Normal),
        ..Style::default()
    }
    .apply(&mut state);
    assert!(!state.dim);
    assert!(!state.bold);
}

#[test]
fn an_attribute_set_to_false_turns_it_off() {
    let mut state = AnsiState {
        italic: true,
        underline: true,
        ..AnsiState::default()
    };

    Style {
        italic: Some(false),
        ..Style::default()
    }
    .apply(&mut state);

    assert!(!state.italic);
    assert!(state.underline, "an unset attribute is kept");
}

#[test]
fn escapes_open_and_close_the_style() {
    let style = Style {
        fg: Some(Color::Ansi256(6)),
        underline: Some(true),
        ..Style::default()
    };

    assert_eq!(
        style.escapes(),
        (
            "\x1b[4m\x1b[38;5;6m".to_owned(),
            "\x1b[24m\x1b[39m".to_owned()
        )
    );
    assert_eq!(Style::default().escapes(), (String::new(), String::new()));
}

#[test]
fn heading_levels_outside_the_range_use_level_six() {
    let styles = HeadingStyles {
        h1: Style {
            fg: Some(Color::Ansi256(1)),
            ..Style::default()
        },
        h6: Style {
            fg: Some(Color::Ansi256(6)),
            ..Style::default()
        },
        ..HeadingStyles::default()
    };

    assert_eq!(styles.for_level(1), styles.h1);
    assert_eq!(styles.for_level(6), styles.h6);
    assert_eq!(styles.for_level(9), styles.h6);
}
