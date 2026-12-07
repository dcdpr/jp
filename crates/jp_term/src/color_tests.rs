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
