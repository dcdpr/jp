use super::*;

const GRUVBOX_DARK: TerminalPalette = TerminalPalette {
    foreground: Rgb {
        r: 0xeb,
        g: 0xdb,
        b: 0xb2,
    },
    background: Rgb {
        r: 0x28,
        g: 0x28,
        b: 0x28,
    },
};

const BLACK_ON_WHITE: TerminalPalette = TerminalPalette {
    foreground: Rgb { r: 0, g: 0, b: 0 },
    background: Rgb {
        r: 0xff,
        g: 0xff,
        b: 0xff,
    },
};

#[test]
fn a_terminal_with_dark_text_on_a_light_background_is_light() {
    assert!(BLACK_ON_WHITE.is_light());
}

#[test]
fn a_terminal_with_light_text_on_a_dark_background_is_not_light() {
    assert!(!GRUVBOX_DARK.is_light());
}

/// Solarized light: text `#657b83` on `#fdf6e3`.
/// Both are muted, so the scheme is decided by which of the two is lighter, not
/// by how light the background is on its own.
#[test]
fn a_muted_light_terminal_is_light() {
    let solarized_light = TerminalPalette {
        foreground: Rgb {
            r: 0x65,
            g: 0x7b,
            b: 0x83,
        },
        background: Rgb {
            r: 0xfd,
            g: 0xf6,
            b: 0xe3,
        },
    };

    assert!(solarized_light.is_light());
}

#[test]
fn a_tint_of_a_dark_terminal_is_lighter_than_its_background() {
    assert_eq!(GRUVBOX_DARK.tint(10), Color::Rgb {
        r: 0x3c,
        g: 0x3a,
        b: 0x36,
    });
}

#[test]
fn a_tint_of_a_light_terminal_is_darker_than_its_background() {
    assert_eq!(BLACK_ON_WHITE.tint(10), Color::Rgb {
        r: 0xe6,
        g: 0xe6,
        b: 0xe6,
    });
}

#[test]
fn a_tint_of_zero_is_the_background() {
    assert_eq!(GRUVBOX_DARK.tint(0), Color::Rgb {
        r: 0x28,
        g: 0x28,
        b: 0x28,
    });
}

#[test]
fn a_tint_past_one_hundred_stops_at_the_foreground() {
    assert_eq!(GRUVBOX_DARK.tint(250), Color::Rgb {
        r: 0xeb,
        g: 0xdb,
        b: 0xb2,
    });
}
