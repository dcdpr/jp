use super::*;

/// A dark background is lightened: gruvbox-dark's `#282828` moved 5% toward
/// white is `#333333`.
#[test]
fn a_stripe_on_a_dark_background_is_lighter() {
    let dark = Color::Rgb {
        r: 0x28,
        g: 0x28,
        b: 0x28,
    };

    assert_eq!(
        stripe_bg(dark),
        Some(Color::Rgb {
            r: 0x33,
            g: 0x33,
            b: 0x33,
        })
    );
}

/// A light background is darkened: gruvbox-light's `#fbf1c7` moved 5% toward
/// black is `#eee5bd`.
#[test]
fn a_stripe_on_a_light_background_is_darker() {
    let light = Color::Rgb {
        r: 0xfb,
        g: 0xf1,
        b: 0xc7,
    };

    assert_eq!(
        stripe_bg(light),
        Some(Color::Rgb {
            r: 0xee,
            g: 0xe5,
            b: 0xbd,
        })
    );
}

/// A palette background stays in the palette: entry 235, `#262626`, moved 5%
/// toward white is `#313131`, nearest entry 236.
#[test]
fn a_stripe_on_a_palette_background_is_a_palette_entry() {
    assert_eq!(stripe_bg(Color::Ansi256(235)), Some(Color::Ansi256(236)));
}

/// A shade that maps back to the palette entry it was taken from would draw the
/// stripe on the same color as the other rows: entry 24, `#005f87`, moved 5%
/// toward white is `#0d678d`, nearest entry 24.
#[test]
fn a_shade_that_collapses_to_its_palette_entry_has_no_stripe() {
    assert_eq!(stripe_bg(Color::Ansi256(24)), None);
}

/// The terminal decides what its 16 colors look like, so there is no value to
/// shade.
#[test]
fn a_terminal_color_has_no_stripe() {
    assert_eq!(stripe_bg(Color::Ansi256(0)), None);
}
