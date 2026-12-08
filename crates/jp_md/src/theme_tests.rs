use super::*;

#[test]
fn an_alpha_of_zero_makes_the_red_channel_a_palette_index() {
    let color = ThemeColor {
        r: 0x12,
        g: 0,
        b: 0,
        a: 0,
    };

    assert_eq!(terminal_color(color), Some(Color::Ansi256(18)));
}

#[test]
fn an_alpha_of_one_stands_for_the_default_color_of_the_terminal() {
    let color = ThemeColor {
        r: 0,
        g: 0,
        b: 0,
        a: 1,
    };

    assert_eq!(terminal_color(color), None);
}

#[test]
fn any_other_alpha_is_an_rgb_color() {
    let opaque = ThemeColor {
        r: 1,
        g: 2,
        b: 3,
        a: 0xff,
    };
    let translucent = ThemeColor { a: 2, ..opaque };

    assert_eq!(
        terminal_color(opaque),
        Some(Color::Rgb { r: 1, g: 2, b: 3 })
    );
    assert_eq!(
        terminal_color(translucent),
        Some(Color::Rgb { r: 1, g: 2, b: 3 })
    );
}
