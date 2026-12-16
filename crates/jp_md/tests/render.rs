//! Terminal rendering of the fixture corpus, snapshotted.
//!
//! Every fixture is rendered as `jp` renders a reply in a terminal: rendered
//! markdown, wrapped and fitted to [`WIDTH`] columns, with hyperlinks and their
//! URLs, and code blocks shaded to the edge.
//! Escapes are written visibly (`\e[4m`, `\e]8;;…\a`), so a snapshot has one
//! line per rendered line and its diff shows which escape moved where.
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

/// The width text wraps at and tables are fitted to: narrow enough that the
/// fixtures' long lines, link labels, and tables wrap.
const WIDTH: usize = 60;

/// `rendered` with the escape and bell characters written as `\e` and `\a`.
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
