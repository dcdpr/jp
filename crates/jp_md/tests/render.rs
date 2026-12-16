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
use jp_term::background::BackgroundFill;

/// Wrap and table width in columns, narrow enough to exercise wrapping on long
/// lines, link labels, and tables.
const WIDTH: usize = 60;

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
