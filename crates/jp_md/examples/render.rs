//! Render a markdown file to the terminal as `jp` renders an assistant reply.
//!
//! ```sh
//! cargo run -p jp_md --example render -- <file> [width] [--hide-url] [--shaded]
//! ```
//!
//! - `width`: the column text wraps at, and the width tables are fitted to.
//!   `0` turns wrapping off, so only the line breaks in the markdown break
//!   lines, and stops fitting tables to a width; table columns are still capped
//!   at 40 characters.
//!   Defaults to `80` when omitted; anything else that is not a number is an
//!   error.
//! - `--hide-url`: hyperlink labels without printing their URL after them, as
//!   `style.markdown.elements.link.hyperlink = "osc8"` does.
//!   Labels are hyperlinks followed by their URL otherwise, as with
//!   `osc8-safe`.
//! - `--shaded`: draw everything on a background, as reasoning is drawn.
//!
//! Code blocks are shaded to the edge of the terminal, as `jp` shades them in a
//! terminal.
//! The file is filtered as model output under `jp`'s default `strip` policy, so
//! terminal controls in it are removed rather than sent to the terminal.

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

/// The column text wraps at when no width is given.
const DEFAULT_WIDTH: usize = 80;

/// The 256-color index of the dark grey background `--shaded` draws on.
const SHADE: u8 = 236;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            // Nothing is left to report a failure to write the message to.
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
    // The source is filtered as `jp` filters a reply; `content` above filters
    // what character references decode to while rendering.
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
