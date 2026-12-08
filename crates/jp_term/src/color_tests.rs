use super::*;

#[test]
fn a_palette_color_is_selected_by_its_index() {
    assert_eq!(Color::Ansi256(236).fg_param(), "38;5;236");
    assert_eq!(Color::Ansi256(236).bg_param(), "48;5;236");
}

#[test]
fn an_rgb_color_is_selected_by_its_channels() {
    let color = Color::Rgb {
        r: 80,
        g: 73,
        b: 69,
    };

    assert_eq!(color.fg_param(), "38;2;80;73;69");
    assert_eq!(color.bg_param(), "48;2;80;73;69");
}

/// The `auto` reasoning background on a gruvbox-dark terminal, `#32312f`, is
/// nearest the 256-color gray `#303030`.
#[test]
fn a_near_gray_maps_to_the_gray_ramp() {
    let color = Color::Rgb {
        r: 0x32,
        g: 0x31,
        b: 0x2f,
    };

    assert_eq!(color.to_ansi256(), Color::Ansi256(236));
}

/// The `auto` reasoning background on a white terminal, `#f2f2f2`, is 4 away
/// per channel from the lightest gray of the ramp, `#eeeeee`, and 13 from the
/// cube's white.
#[test]
fn a_light_gray_maps_to_the_lightest_ramp_entry() {
    let color = Color::Rgb {
        r: 0xf2,
        g: 0xf2,
        b: 0xf2,
    };

    assert_eq!(color.to_ansi256(), Color::Ansi256(255));
}

#[test]
fn a_saturated_color_maps_to_the_color_cube() {
    // `#fabd2f` is nearest the cube's `#ffaf00`: 250 is nearest 255, 189 is
    // nearest 175, and 47 is one nearer to 0 than to 95.
    let color = Color::Rgb {
        r: 0xfa,
        g: 0xbd,
        b: 0x2f,
    };

    assert_eq!(color.to_ansi256(), Color::Ansi256(214));
}

#[test]
fn a_palette_color_is_left_alone() {
    assert_eq!(Color::Ansi256(42).to_ansi256(), Color::Ansi256(42));
}
