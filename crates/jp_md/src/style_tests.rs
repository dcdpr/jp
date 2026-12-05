use super::*;

#[test]
fn overlay_replaces_only_the_attributes_the_override_sets() {
    let base = Style {
        fg: Some(Color::Ansi256(4).into()),
        intensity: Some(Intensity::Bold),
        ..Style::default()
    };
    let over = Style {
        fg: Some(Color::Ansi256(1).into()),
        italic: Some(true),
        ..Style::default()
    };

    assert_eq!(base.overlay(over), Style {
        fg: Some(Color::Ansi256(1).into()),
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
        fg: Some(Color::Ansi256(6).into()),
        underline: Some(true),
        ..Style::default()
    };

    let plain = AnsiState::default();

    assert_eq!(
        style.escapes_from(&plain),
        (
            "\x1b[4m\x1b[38;5;6m".to_owned(),
            "\x1b[24m\x1b[39m".to_owned()
        )
    );
    assert_eq!(
        Style::default().escapes_from(&plain),
        (String::new(), String::new())
    );
}

#[test]
fn escapes_return_to_the_background_they_start_from() {
    let shaded = AnsiState {
        background: Some("48;5;236".into()),
        ..AnsiState::default()
    };

    // A background of its own returns to the one around it, not to none.
    let colored = Style {
        bg: Some(Color::Ansi256(1).into()),
        ..Style::default()
    };
    assert_eq!(
        colored.escapes_from(&shaded),
        ("\x1b[48;5;1m".to_owned(), "\x1b[48;5;236m".to_owned())
    );

    // The terminal's own background leaves the shade and comes back to it.
    let terminal = Style {
        bg: Some(ElementColor::Default),
        ..Style::default()
    };
    assert_eq!(
        terminal.escapes_from(&shaded),
        ("\x1b[49m".to_owned(), "\x1b[48;5;236m".to_owned())
    );
}

#[test]
fn an_inherited_attribute_replaces_the_one_it_is_laid_over() {
    let base = Style {
        fg: Some(Color::Ansi256(4).into()),
        bg: Some(Color::Ansi256(236).into()),
        intensity: Some(Intensity::Bold),
        ..Style::default()
    };
    let over = Style {
        fg: Some(ElementColor::Inherit),
        bg: Some(ElementColor::Inherit),
        intensity: Some(Intensity::Inherit),
        ..Style::default()
    };

    assert_eq!(base.overlay(over), over);
}

#[test]
fn an_inherited_attribute_keeps_the_value_of_the_surrounding_text() {
    let mut state = AnsiState {
        bold: true,
        foreground: Some("38;5;4".into()),
        background: Some("48;5;236".into()),
        ..AnsiState::default()
    };

    Style {
        fg: Some(ElementColor::Inherit),
        bg: Some(ElementColor::Inherit),
        intensity: Some(Intensity::Inherit),
        ..Style::default()
    }
    .apply(&mut state);

    assert!(state.bold);
    assert_eq!(state.foreground.as_deref(), Some("38;5;4"));
    assert_eq!(state.background.as_deref(), Some("48;5;236"));
}

#[test]
fn the_default_color_is_the_terminals_own() {
    let mut state = AnsiState {
        foreground: Some("38;5;4".into()),
        background: Some("48;5;236".into()),
        ..AnsiState::default()
    };

    Style {
        fg: Some(ElementColor::Default),
        bg: Some(ElementColor::Default),
        ..Style::default()
    }
    .apply(&mut state);

    assert_eq!(state.foreground, None);
    assert_eq!(state.background, None);
}

#[test]
fn a_style_that_only_inherits_is_empty() {
    let inherits = Style {
        fg: Some(ElementColor::Inherit),
        bg: Some(ElementColor::Inherit),
        intensity: Some(Intensity::Inherit),
        ..Style::default()
    };
    let resets = Style {
        fg: Some(ElementColor::Default),
        ..Style::default()
    };

    assert!(inherits.is_empty());
    assert!(!resets.is_empty());
}

#[test]
fn only_a_color_names_a_color() {
    assert_eq!(
        ElementColor::Color(Color::Ansi256(4)).color(),
        Some(Color::Ansi256(4))
    );
    assert_eq!(ElementColor::Inherit.color(), None);
    assert_eq!(ElementColor::Default.color(), None);
}

#[test]
fn heading_levels_outside_the_range_use_level_six() {
    let styles = HeadingStyles {
        h1: Style {
            fg: Some(Color::Ansi256(1).into()),
            ..Style::default()
        },
        h6: Style {
            fg: Some(Color::Ansi256(6).into()),
            ..Style::default()
        },
        ..HeadingStyles::default()
    };

    assert_eq!(styles.for_level(1), styles.h1);
    assert_eq!(styles.for_level(6), styles.h6);
    assert_eq!(styles.for_level(9), styles.h6);
}
