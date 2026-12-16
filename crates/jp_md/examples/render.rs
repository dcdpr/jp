//! Render a markdown file to the terminal as `jp` renders an assistant reply.
//!
//! ```sh
//! cargo run -p jp_md --example render -- <file> [width] [--hide-url] [--shaded] \
//!     [--source] [--stripe always|auto|off]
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
//!   blocks on a terminal with 24-bit color.
//! - `--source`: Show markdown as source (`style.markdown.display = "source"`)
//!   instead of rendered.
//!   Tables are drawn with `|` rather than as a box.
//! - `--stripe`: Which tables have every second body row striped, as
//!   `style.markdown.elements.table.stripe` sets it.
//!   Defaults to `auto`, which stripes a `source` table with a wrapped row.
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
    style::{MarkdownStyleSheet, Stripe, TableStyles},
};
use jp_term::{
    background::{BackgroundFill, DefaultBackground},
    color::Color,
    sanitize::{ContentClass, SanitizeMode, sanitize_str},
};

/// Default wrap width in columns.
const DEFAULT_WIDTH: usize = 80;

/// The `--shaded` background.
///
/// RGB rather than a palette index, as reasoning is shaded on a terminal with
/// 24-bit color: a palette background cannot be shaded further, so table
/// stripes would not show on it.
const SHADE: Color = Color::Rgb {
    r: 0x30,
    g: 0x30,
    b: 0x30,
};

/// The usage line printed when no file is given.
const USAGE: &str =
    "usage: render <file> [width] [--hide-url] [--shaded] [--source] [--stripe always|auto|off]";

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
    let path = args.first().ok_or(USAGE)?;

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
                color: SHADE,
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
    let display = if args.iter().any(|arg| arg == "--source") {
        DisplayMode::Source
    } else {
        DisplayMode::Rendered
    };
    let sheet = MarkdownStyleSheet {
        table: TableStyles {
            stripe: stripe(&args)?,
            ..TableStyles::default()
        },
        ..MarkdownStyleSheet::default()
    };

    let rendered = Formatter::with_width(width)
        .terminal_width(width)
        .code_fill(BackgroundFill::Terminal)
        .display_mode(display)
        .style_sheet(sheet)
        .hyperlinks(hyperlinks)
        .format_terminal_with(&markdown, &options)
        .map_err(|error| format!("cannot render {path}: {error}"))?;

    io::stdout()
        .write_all(rendered.as_bytes())
        .map_err(|error| format!("cannot write to stdout: {error}"))
}

/// The value of `--stripe` in `args`, or `None` to keep the default.
fn stripe(args: &[String]) -> Result<Option<Stripe>, String> {
    let Some(index) = args.iter().position(|arg| arg == "--stripe") else {
        return Ok(None);
    };

    match args.get(index + 1).map(String::as_str) {
        Some("always") => Ok(Some(Stripe::Always)),
        Some("auto") => Ok(Some(Stripe::Auto)),
        Some("off") => Ok(Some(Stripe::Off)),
        other => Err(format!(
            "invalid --stripe {other:?}: expected always, auto, or off"
        )),
    }
}
