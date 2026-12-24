//! Render a markdown file to the terminal as `jp` renders an assistant reply.
//!
//! ```sh
//! cargo run -p jp_md --example render -- <file> [width] [--hide-url] [--shaded] \
//!     [--256-color] [--light] [--no-detect] [--source] [--stripe always|auto|off]
//! ```
//!
//! The terminal is asked for its colors at startup, as `jp` asks it, and the
//! answer picks the syntax theme (`gruvbox-light` or `gruvbox-dark`), tints the
//! `--shaded` background, and is what table stripes are a shade of.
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
//! - `--shaded`: Render the output on a background, as reasoning is drawn: the
//!   terminal's background tinted 5% toward its text color, or a fixed dark
//!   gray when the terminal's colors are unknown.
//! - `--256-color`: Draw backgrounds as the nearest 256-color palette entry, as
//!   `jp` does on a terminal without 24-bit color.
//! - `--light`: Use the `gruvbox-light` theme whatever the terminal's colors,
//!   as `style.markdown.theme = "gruvbox-light"` does.
//! - `--no-detect`: Don't ask the terminal for its colors, as when it does not
//!   answer: table stripes fall back to a normal-intensity border.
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
    time::Duration,
};

use jp_md::{
    display::{DisplayMode, Hyperlinks},
    format::{Formatter, TerminalOptions},
    style::{MarkdownStyleSheet, Stripe, TableStyles},
};
use jp_term::{
    background::{BackgroundFill, DefaultBackground},
    color::Color,
    palette::{self, TerminalPalette},
    sanitize::{ContentClass, SanitizeMode, sanitize_str},
};

/// Default wrap width in columns.
const DEFAULT_WIDTH: usize = 80;

/// The `--shaded` background when the terminal's colors are unknown, standing
/// in for a configured reasoning background.
const FALLBACK_SHADE: Color = Color::Rgb {
    r: 0x30,
    g: 0x30,
    b: 0x30,
};

/// How far `--shaded` tints the terminal's background toward its text, as `jp`
/// tints reasoning.
const SHADE_TINT_PERCENT: u8 = 5;

/// How long to wait for the terminal to report its colors, as `jp` waits.
const DETECT_TIMEOUT: Duration = Duration::from_secs(1);

/// The usage line printed when no file is given.
const USAGE: &str = "usage: render <file> [width] [--hide-url] [--shaded] [--256-color] [--light] \
                     [--no-detect] [--source] [--stripe always|auto|off]";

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

/// The command line, parsed.
struct Args {
    /// The markdown file to render.
    path: String,

    /// The column text wraps at and tables are fitted to.
    width: usize,

    /// Whether a link's URL is left out after its label.
    hide_url: bool,

    /// Whether the output sits on a background, as reasoning does.
    shaded: bool,

    /// Whether backgrounds are drawn from the 256-color palette.
    palette: bool,

    /// Whether the `gruvbox-light` theme is used whatever the terminal's
    /// colors.
    light: bool,

    /// Whether the terminal is asked for its colors.
    detect: bool,

    /// Whether markdown is shown as source.
    source: bool,

    /// Which tables are striped, or `None` for the default.
    stripe: Option<Stripe>,
}

impl Args {
    /// Parse `args`, the command line without the program name.
    fn parse(args: &[String]) -> Result<Self, String> {
        let path = args.first().ok_or(USAGE)?.clone();
        let width = match args.get(1).filter(|arg| !arg.starts_with("--")) {
            None => DEFAULT_WIDTH,
            Some(width) => width
                .parse()
                .map_err(|_| format!("invalid width {width:?}: expected a number of columns"))?,
        };
        let flag = |name: &str| args.iter().any(|arg| arg == name);

        Ok(Self {
            path,
            width,
            hide_url: flag("--hide-url"),
            shaded: flag("--shaded"),
            palette: flag("--256-color"),
            light: flag("--light"),
            detect: !flag("--no-detect"),
            source: flag("--source"),
            stripe: stripe(args)?,
        })
    }

    /// The terminal's colors, or `None` when they are not asked for or it does
    /// not answer.
    fn terminal_palette(&self) -> Option<TerminalPalette> {
        self.detect
            .then(|| palette::detect(DETECT_TIMEOUT).ok())
            .flatten()
    }

    /// `color` as the terminal draws it: the nearest palette entry with
    /// `--256-color`.
    fn drawn(&self, color: Color) -> Color {
        if self.palette {
            color.to_ansi256()
        } else {
            color
        }
    }

    /// The background the output sits on, if any.
    fn background(&self, terminal: Option<TerminalPalette>) -> Option<DefaultBackground> {
        let shade = terminal.map_or(FALLBACK_SHADE, |palette| palette.tint(SHADE_TINT_PERCENT));

        self.shaded.then(|| DefaultBackground {
            color: self.drawn(shade),
            fill: BackgroundFill::Terminal,
        })
    }

    /// The formatter the file is rendered with, in a terminal of `terminal`'s
    /// colors.
    fn formatter(&self, terminal: Option<TerminalPalette>) -> Formatter {
        let light = self.light || terminal.is_some_and(TerminalPalette::is_light);
        let sheet = MarkdownStyleSheet {
            table: TableStyles {
                stripe: self.stripe,
                ..TableStyles::default()
            },
            ..MarkdownStyleSheet::default()
        };

        Formatter::with_width(self.width)
            .terminal_width(self.width)
            .terminal_background(terminal.map(|palette| self.drawn(palette.background.into())))
            .theme(Some(if light {
                "gruvbox-light"
            } else {
                "gruvbox-dark"
            }))
            .code_fill(BackgroundFill::Terminal)
            .display_mode(if self.source {
                DisplayMode::Source
            } else {
                DisplayMode::Rendered
            })
            .style_sheet(sheet)
            .hyperlinks(if self.hide_url {
                Hyperlinks::HideUrl
            } else {
                Hyperlinks::ShowUrl
            })
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let args = Args::parse(&args)?;
    let path = &args.path;
    let terminal = args.terminal_palette();

    let markdown =
        fs::read_to_string(path).map_err(|error| format!("cannot read {path}: {error}"))?;
    // Sanitize raw input the same way `jp` sanitizes a reply;
    // `TerminalOptions::content` sanitizes decoded character references during
    // rendering.
    let markdown = sanitize_str(&markdown, ContentClass::ModelOutput, SanitizeMode::Strip);
    let options = TerminalOptions {
        default_background: args.background(terminal),
        content: Some((ContentClass::ModelOutput, SanitizeMode::Strip)),
        ..TerminalOptions::default()
    };

    let rendered = args
        .formatter(terminal)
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
