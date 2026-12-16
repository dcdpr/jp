//! Snapshot tests for terminal rendering of the markdown fixture corpus.
//!
//! Each fixture is rendered with `jp`'s terminal reply settings: rendered
//! markdown wrapped to [`WIDTH`] columns, OSC 8 hyperlinks with visible URLs,
//! and code blocks filled to the terminal edge.
//! ANSI escape sequences are formatted visibly (`\e[4m`, `\e]8;;…\a`) so each
//! snapshot line corresponds to one rendered line.
#![expect(
    clippy::tests_outside_test_module,
    reason = "integration tests need no cfg(test) module: rust-lang/rust-clippy#11024"
)]

use std::fs;

use jp_md::{
    display::{DisplayMode, Hyperlinks},
    format::{Formatter, TerminalOptions},
};
use jp_term::{
    background::{BackgroundFill, DefaultBackground},
    color::Color,
};

/// Wrap and table width in columns, narrow enough to exercise wrapping on long
/// lines, link labels, and tables.
const WIDTH: usize = 60;

/// The fixture of tables with wrapped rows, for the stripe snapshots.
const STRIPED_TABLES: &str = "tests/fixtures/striped-tables.md";

/// A dark terminal's own background, gruvbox-dark's.
const DARK_TERMINAL: Color = Color::Rgb {
    r: 0x28,
    g: 0x28,
    b: 0x28,
};

/// A light terminal's own background, gruvbox-light's.
const LIGHT_TERMINAL: Color = Color::Rgb {
    r: 0xfb,
    g: 0xf1,
    b: 0xc7,
};

/// A reasoning background on a dark terminal with 24-bit color.
const REASONING_RGB: Color = Color::Rgb {
    r: 0x30,
    g: 0x30,
    b: 0x30,
};

/// The same background on a terminal without 24-bit color, where `jp` draws it
/// as the nearest palette entry.
const REASONING_256: Color = Color::Ansi256(236);

/// The terminal in which a striped table is rendered.
struct Terminal {
    /// The syntax theme.
    theme: &'static str,

    /// The terminal's own background, or `None` when it did not report it.
    background: Option<Color>,

    /// A shaded region the table sits in, such as reasoning.
    region: Option<Color>,
}

/// Replace ESC and BEL bytes with `\e` and `\a` for readable snapshots.
fn visible_escapes(rendered: &str) -> String {
    rendered.replace('\x1b', "\\e").replace('\x07', "\\a")
}

#[test]
fn fixtures_render_to_the_terminal() {
    let glob_pattern = "tests/fixtures/*.md";
    let paths: Vec<_> = glob::glob(glob_pattern)
        .expect("valid glob pattern")
        .filter_map(Result::ok)
        .collect();

    assert!(!paths.is_empty(), "No fixtures found in {glob_pattern}");

    let formatter = Formatter::with_width(WIDTH)
        .terminal_width(WIDTH)
        .code_fill(BackgroundFill::Terminal)
        .display_mode(DisplayMode::Rendered)
        .hyperlinks(Hyperlinks::ShowUrl);

    for path in paths {
        let name = path.file_stem().expect("file name").to_string_lossy();
        let content = fs::read_to_string(&path).expect("readable fixture");
        let rendered = formatter
            .format_terminal_with(&content, &TerminalOptions::default())
            .expect("fixture renders");

        insta::with_settings!({
            description => format!("Source: {name}, rendered at {WIDTH} columns"),
            omit_expression => true,
        }, {
            insta::assert_snapshot!(name.as_ref(), visible_escapes(&rendered));
        });
    }
}

/// Render [`STRIPED_TABLES`] as source in `terminal`.
fn striped_tables(terminal: &Terminal) -> String {
    let content = fs::read_to_string(STRIPED_TABLES).expect("readable fixture");
    let options = TerminalOptions {
        default_background: terminal.region.map(|color| DefaultBackground {
            color,
            fill: BackgroundFill::Terminal,
        }),
        ..TerminalOptions::default()
    };

    let rendered = Formatter::with_width(WIDTH)
        .terminal_width(WIDTH)
        .terminal_background(terminal.background)
        .theme(Some(terminal.theme))
        .code_fill(BackgroundFill::Terminal)
        .display_mode(DisplayMode::Source)
        .hyperlinks(Hyperlinks::ShowUrl)
        .format_terminal_with(&content, &options)
        .expect("fixture renders");

    visible_escapes(&rendered)
}

/// The stripe is a shade of whatever the table sits on: the terminal's own
/// background, dark or light, or a reasoning background drawn in 24-bit color
/// or from the 256-color palette.
/// The syntax theme plays no part, so a light theme on a dark terminal or the
/// reverse still stripes readably.
/// With no background known, striped rows have a normal-intensity border
/// instead.
#[test]
fn striped_tables_are_shaded_from_the_background_under_them() {
    let cases = [
        ("striped-tables-dark", Terminal {
            theme: "gruvbox-dark",
            background: Some(DARK_TERMINAL),
            region: None,
        }),
        ("striped-tables-light", Terminal {
            theme: "gruvbox-light",
            background: Some(LIGHT_TERMINAL),
            region: None,
        }),
        ("striped-tables-mismatched-theme", Terminal {
            theme: "gruvbox-dark",
            background: Some(LIGHT_TERMINAL),
            region: None,
        }),
        ("striped-tables-reasoning", Terminal {
            theme: "gruvbox-dark",
            background: Some(DARK_TERMINAL),
            region: Some(REASONING_RGB),
        }),
        ("striped-tables-reasoning-256", Terminal {
            theme: "gruvbox-dark",
            background: Some(DARK_TERMINAL.to_ansi256()),
            region: Some(REASONING_256),
        }),
        ("striped-tables-unknown-colors", Terminal {
            theme: "gruvbox-dark",
            background: None,
            region: None,
        }),
    ];

    for (name, terminal) in cases {
        insta::with_settings!({
            description => format!(
                "Source: striped-tables, as source at {WIDTH} columns, {}, terminal background \
                 {:?}, region {:?}",
                terminal.theme, terminal.background, terminal.region,
            ),
            omit_expression => true,
        }, {
            insta::assert_snapshot!(name, striped_tables(&terminal));
        });
    }
}
