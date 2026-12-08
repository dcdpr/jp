use serde::de::value::Error as ValueError;
use serde_json::{from_str, to_string};

use super::*;

#[test]
fn parse_ansi256_from_str() {
    assert_eq!("236".parse::<Color>().unwrap(), Color::Ansi256(236));
    assert_eq!("0".parse::<Color>().unwrap(), Color::Ansi256(0));
    assert_eq!("255".parse::<Color>().unwrap(), Color::Ansi256(255));
}

#[test]
fn parse_hex_rgb_from_str() {
    assert_eq!("#504945".parse::<Color>().unwrap(), Color::Rgb {
        r: 80,
        g: 73,
        b: 69
    });
    assert_eq!("#FFFFFF".parse::<Color>().unwrap(), Color::Rgb {
        r: 255,
        g: 255,
        b: 255
    });
    assert_eq!("#000000".parse::<Color>().unwrap(), Color::Rgb {
        r: 0,
        g: 0,
        b: 0
    });
}

#[test]
fn parse_named_ansi_from_str() {
    assert_eq!("black".parse::<Color>().unwrap(), Color::Ansi256(0));
    assert_eq!("red".parse::<Color>().unwrap(), Color::Ansi256(1));
    assert_eq!("green".parse::<Color>().unwrap(), Color::Ansi256(2));
    assert_eq!("yellow".parse::<Color>().unwrap(), Color::Ansi256(3));
    assert_eq!("YELLOW".parse::<Color>().unwrap(), Color::Ansi256(3));
    assert_eq!("blue".parse::<Color>().unwrap(), Color::Ansi256(4));
    assert_eq!("magenta".parse::<Color>().unwrap(), Color::Ansi256(5));
    assert_eq!("cyan".parse::<Color>().unwrap(), Color::Ansi256(6));
    assert_eq!("white".parse::<Color>().unwrap(), Color::Ansi256(7));
    assert_eq!("bright_black".parse::<Color>().unwrap(), Color::Ansi256(8));
    assert_eq!("bright-black".parse::<Color>().unwrap(), Color::Ansi256(8));
    assert_eq!("gray".parse::<Color>().unwrap(), Color::Ansi256(8));
    assert_eq!("grey".parse::<Color>().unwrap(), Color::Ansi256(8));
    assert_eq!("bright_red".parse::<Color>().unwrap(), Color::Ansi256(9));
    assert_eq!("bright_green".parse::<Color>().unwrap(), Color::Ansi256(10));
    assert_eq!(
        "bright_yellow".parse::<Color>().unwrap(),
        Color::Ansi256(11)
    );
    assert_eq!(
        "bright-yellow".parse::<Color>().unwrap(),
        Color::Ansi256(11)
    );
    assert_eq!("bright_blue".parse::<Color>().unwrap(), Color::Ansi256(12));
    assert_eq!(
        "bright_magenta".parse::<Color>().unwrap(),
        Color::Ansi256(13)
    );
    assert_eq!("bright_cyan".parse::<Color>().unwrap(), Color::Ansi256(14));
    assert_eq!("bright_white".parse::<Color>().unwrap(), Color::Ansi256(15));
}

#[test]
fn parse_invalid() {
    assert!("256".parse::<Color>().is_err());
    assert!("-1".parse::<Color>().is_err());
    assert!("#50494".parse::<Color>().is_err());
    assert!("#GGGGGG".parse::<Color>().is_err());
    assert!("hello".parse::<Color>().is_err());
}

#[test]
fn serde_roundtrip_ansi256() {
    let c = Color::Ansi256(236);
    let json = to_string(&c).unwrap();
    assert_eq!(json, "236");
    assert_eq!(from_str::<Color>(&json).unwrap(), c);
}

#[test]
fn serde_roundtrip_rgb() {
    let c = Color::Rgb {
        r: 80,
        g: 73,
        b: 69,
    };
    let json = to_string(&c).unwrap();
    assert_eq!(json, "\"#504945\"");
    assert_eq!(from_str::<Color>(&json).unwrap(), c);
}

#[test]
fn deserialize_string_number() {
    assert_eq!(from_str::<Color>("\"236\"").unwrap(), Color::Ansi256(236));
}

#[test]
fn palette_index_accepts_both_ends_of_the_palette() {
    assert_eq!(palette_index::<_, ValueError>(0_i64), Ok(Color::Ansi256(0)));
    assert_eq!(
        palette_index::<_, ValueError>(255_u64),
        Ok(Color::Ansi256(255))
    );
}

#[test]
fn palette_index_rejects_an_index_outside_the_palette() {
    assert_eq!(
        palette_index::<_, ValueError>(256_u64)
            .unwrap_err()
            .to_string(),
        "color index 256 out of range 0-255"
    );
    assert_eq!(
        palette_index::<_, ValueError>(-1_i64)
            .unwrap_err()
            .to_string(),
        "color index -1 out of range 0-255"
    );
}

#[test]
fn deserialize_rejects_an_index_outside_the_palette() {
    // `serde_json` appends where in the input the value sits.
    assert_eq!(
        from_str::<Color>("256").unwrap_err().to_string(),
        "color index 256 out of range 0-255 at line 1 column 3"
    );
    assert_eq!(
        from_str::<Color>("-1").unwrap_err().to_string(),
        "color index -1 out of range 0-255 at line 1 column 2"
    );
}

#[test]
fn an_element_color_is_a_color_or_one_of_two_keywords() {
    assert_eq!(
        "inherit".parse::<ElementColor>().unwrap(),
        ElementColor::Inherit
    );
    assert_eq!(
        "default".parse::<ElementColor>().unwrap(),
        ElementColor::Default
    );
    assert_eq!(
        "DEFAULT".parse::<ElementColor>().unwrap(),
        ElementColor::Default
    );
    assert_eq!(
        "236".parse::<ElementColor>().unwrap(),
        ElementColor::Color(Color::Ansi256(236))
    );
    assert_eq!(
        "yellow".parse::<ElementColor>().unwrap(),
        ElementColor::Color(Color::Ansi256(3))
    );
    assert_eq!(
        "#504945".parse::<ElementColor>().unwrap(),
        ElementColor::Color(Color::Rgb {
            r: 80,
            g: 73,
            b: 69
        })
    );
}

#[test]
fn an_invalid_element_color_names_the_accepted_values() {
    assert_eq!(
        "nope".parse::<ElementColor>().unwrap_err().to_string(),
        "invalid color: \"nope\" (expected a number 0-255, #RRGGBB, a named ANSI color, \
         `default`, or `inherit`)"
    );
}

#[test]
fn an_element_color_is_written_the_way_it_is_read() {
    let rgb = ElementColor::Color(Color::Rgb {
        r: 80,
        g: 73,
        b: 69,
    });

    assert_eq!(to_string(&ElementColor::Inherit).unwrap(), "\"inherit\"");
    assert_eq!(to_string(&ElementColor::Default).unwrap(), "\"default\"");
    assert_eq!(
        to_string(&ElementColor::Color(Color::Ansi256(236))).unwrap(),
        "236"
    );
    assert_eq!(to_string(&rgb).unwrap(), "\"#504945\"");

    assert_eq!(
        from_str::<ElementColor>("\"inherit\"").unwrap(),
        ElementColor::Inherit
    );
    assert_eq!(
        from_str::<ElementColor>("\"default\"").unwrap(),
        ElementColor::Default
    );
    assert_eq!(
        from_str::<ElementColor>("236").unwrap(),
        ElementColor::Color(Color::Ansi256(236))
    );
    assert_eq!(from_str::<ElementColor>("\"#504945\"").unwrap(), rgb);
    assert_eq!(
        from_str::<ElementColor>("256").unwrap_err().to_string(),
        "color index 256 out of range 0-255 at line 1 column 3"
    );
}
