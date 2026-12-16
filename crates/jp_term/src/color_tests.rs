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

/// `#0d0d0e` averages to 13 truncated, which is as far from gray `#080808` as
/// from `#121212`, but its squared distance to `#121212` is the smaller: 66
/// against 86.
#[test]
fn a_gray_is_picked_by_its_distance_not_the_truncated_average() {
    let color = Color::Rgb {
        r: 0x0d,
        g: 0x0d,
        b: 0x0e,
    };

    assert_eq!(color.to_ansi256(), Color::Ansi256(233));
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
fn a_blend_moves_each_channel_toward_the_target() {
    let background = Color::Rgb {
        r: 0x28,
        g: 0x28,
        b: 0x28,
    };
    let foreground = Color::Rgb {
        r: 0xeb,
        g: 0xdb,
        b: 0xb2,
    };

    assert_eq!(
        background.blend(foreground, 10),
        Some(Color::Rgb {
            r: 0x3c,
            g: 0x3a,
            b: 0x36,
        })
    );
}

#[test]
fn a_blend_past_one_hundred_stops_at_the_target() {
    let target = Color::Rgb {
        r: 0xeb,
        g: 0xdb,
        b: 0xb2,
    };

    assert_eq!(
        Color::Rgb { r: 0, g: 0, b: 0 }.blend(target, 250),
        Some(target)
    );
}

/// A palette entry is whatever color the terminal assigns it, so there is no
/// value to blend from or toward.
#[test]
fn a_blend_with_a_palette_color_has_no_result() {
    let rgb = Color::Rgb { r: 0, g: 0, b: 0 };

    assert_eq!(Color::Ansi256(236).blend(rgb, 10), None);
    assert_eq!(rgb.blend(Color::Ansi256(236), 10), None);
}

#[test]
fn a_gray_ramp_entry_has_its_rgb_value() {
    assert_eq!(
        Color::Ansi256(236).to_rgb(),
        Some(Color::Rgb {
            r: 0x30,
            g: 0x30,
            b: 0x30,
        })
    );
}

/// Entry 214 is the cube's `#ffaf00`: red level 5, green level 2, blue level 0.
#[test]
fn a_color_cube_entry_has_its_rgb_value() {
    assert_eq!(
        Color::Ansi256(214).to_rgb(),
        Some(Color::Rgb {
            r: 0xff,
            g: 0xaf,
            b: 0x00,
        })
    );
}

/// Every entry of the cube and the gray ramp maps back to itself.
#[test]
fn a_palette_entry_survives_the_round_trip_through_rgb() {
    for index in 16..=255 {
        let rgb = Color::Ansi256(index)
            .to_rgb()
            .expect("a fixed palette entry");
        assert_eq!(rgb.to_ansi256(), Color::Ansi256(index), "{index}");
    }
}

/// The terminal decides what its 16 colors look like.
#[test]
fn a_terminal_color_has_no_rgb_value() {
    assert_eq!(Color::Ansi256(0).to_rgb(), None);
    assert_eq!(Color::Ansi256(15).to_rgb(), None);
}

#[test]
fn an_rgb_color_is_its_own_rgb_value() {
    let color = Color::Rgb { r: 1, g: 2, b: 3 };

    assert_eq!(color.to_rgb(), Some(color));
}

#[test]
fn a_dark_background_is_not_light() {
    let gruvbox_dark = Color::Rgb {
        r: 0x28,
        g: 0x28,
        b: 0x28,
    };

    assert_eq!(gruvbox_dark.is_light(), Some(false));
    assert_eq!(Color::Ansi256(236).is_light(), Some(false));
}

#[test]
fn a_light_background_is_light() {
    let gruvbox_light = Color::Rgb {
        r: 0xfb,
        g: 0xf1,
        b: 0xc7,
    };

    assert_eq!(gruvbox_light.is_light(), Some(true));
    assert_eq!(Color::Ansi256(255).is_light(), Some(true));
}

#[test]
fn a_terminal_color_has_no_known_brightness() {
    assert_eq!(Color::Ansi256(0).is_light(), None);
}

#[test]
fn a_palette_color_is_left_alone() {
    assert_eq!(Color::Ansi256(42).to_ansi256(), Color::Ansi256(42));
}
