//! Render a markdown file to the terminal as `jp` renders an assistant reply.
//!
//! ```sh
//! cargo run -p jp_md --example render -- <file> [width] [--hide-url] [--shaded]
//! ```
//!
//! `crates/jp_md/tests/fixtures/line-prefixes.md` exercises inline styles
//! against list indents, quote bars, and tables; its rendering at 60 columns is
//! also snapshotted by `tests/render.rs`.
//!
//! - `width`: Maximum column width for text wrapping and table layout.
//!   `0` disables text wrapping and table width fitting (table columns remain
//!   capped at 40 characters).
//!   Defaults to `80`; non-numeric values return an error.
//! - `--hide-url`: Render link labels as OSC 8 hyperlinks without appending the
//!   URL (matching `style.markdown.elements.link.hyperlink = "osc8"`).
//!   By default, both the hyperlink and the URL are shown (`osc8-safe`).
//! - `--shaded`: Render the output on a dark background, matching reasoning
//!   blocks.
//!
//! Code blocks fill their background to the right edge of the terminal.
//! Input is sanitized as model output under `jp`'s default `strip` policy,
//! removing raw terminal escape sequences.

use std::{
    env, fs,
    io::{self, Write as _},
    process::ExitCode,
};

use jp_md::{
    display::{DisplayMode, Hyperlinks},
    format::{Formatter, TerminalOptions},
};
use jp_term::{
    background::{BackgroundFill, DefaultBackground},
    color::Color,
    sanitize::{ContentClass, SanitizeMode, sanitize_str},
};

/// Default wrap width in columns.
const DEFAULT_WIDTH: usize = 80;

/// ANSI 256-color index for the `--shaded` background.
const SHADE: u8 = 236;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            // Ignore write errors to stderr; there is nowhere else to report them.
            drop(writeln!(io::stderr(), "{message}"));
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let path = args
        .first()
        .ok_or("usage: render <file> [width] [--hide-url] [--shaded]")?;

    let width = match args.get(1).filter(|arg| !arg.starts_with("--")) {
        None => DEFAULT_WIDTH,
        Some(width) => width
            .parse()
            .map_err(|_| format!("invalid width {width:?}: expected a number of columns"))?,
    };
    let hyperlinks = if args.iter().any(|arg| arg == "--hide-url") {
        Hyperlinks::HideUrl
    } else {
        Hyperlinks::ShowUrl
    };
    let options = TerminalOptions {
        default_background: args
            .iter()
            .any(|arg| arg == "--shaded")
            .then_some(DefaultBackground {
                color: Color::Ansi256(SHADE),
                fill: BackgroundFill::Terminal,
            }),
        content: Some((ContentClass::ModelOutput, SanitizeMode::Strip)),
        ..TerminalOptions::default()
    };

    let markdown =
        fs::read_to_string(path).map_err(|error| format!("cannot read {path}: {error}"))?;
    // Sanitize raw input the same way `jp` sanitizes a reply;
    // `TerminalOptions::content` sanitizes decoded character references during
    // rendering.
    let markdown = sanitize_str(&markdown, ContentClass::ModelOutput, SanitizeMode::Strip);
    let rendered = Formatter::with_width(width)
        .terminal_width(width)
        .code_fill(BackgroundFill::Terminal)
        .display_mode(DisplayMode::Rendered)
        .hyperlinks(hyperlinks)
        .format_terminal_with(&markdown, &options)
        .map_err(|error| format!("cannot render {path}: {error}"))?;

    io::stdout()
        .write_all(rendered.as_bytes())
        .map_err(|error| format!("cannot write to stdout: {error}"))
}
