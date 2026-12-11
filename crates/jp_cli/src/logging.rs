//! Tracing setup: the always-on trace log file, and the opt-in stderr layer.
//!
//! [`configure_logging`] installs both layers once per run and returns the
//! [`TracingGuard`] that decides whether the trace log outlives the run.

use std::{
    fs,
    io::{self, IsTerminal as _, stderr},
    sync::Mutex,
};

use camino::{Utf8Path, Utf8PathBuf};
use camino_tempfile::NamedUtf8TempFile;
use jp_printer::OutputFormat;
use tracing::level_filters::LevelFilter;
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

/// The format used for log output on stderr.
#[derive(Debug, Default, Clone, Copy, clap::ValueEnum)]
pub(crate) enum LogFormat {
    /// Automatically detect: use "text" for terminals, "json" otherwise.
    #[default]
    Auto,

    /// Human-readable compact text format with ANSI colors.
    Text,

    /// Machine-readable JSON format, one object per line.
    Json,
}

const JP_CRATES: &[&str] = &[
    "attachment",
    "attachment_bear_note",
    "attachment_cmd_output",
    "attachment_file_content",
    "attachment_http_content",
    "attachment_internal",
    "attachment_mcp_resources",
    "cli",
    "config",
    "conversation",
    "format",
    "id",
    "inquire",
    "llm",
    "macro",
    "mcp",
    "md",
    "openrouter",
    "printer",
    "serde",
    "storage",
    "task",
    "term",
    "test",
    "tombmap",
    "tool",
    "workspace",
];

pub(crate) struct TracingGuard {
    sink: Option<TraceSink>,
}

/// Where the full trace log is written.
enum TraceSink {
    /// A delete-on-drop temp file, kept only when [`TracingGuard::persist`] is
    /// called for a failed run or under `JP_DEBUG=1`.
    Temp(NamedUtf8TempFile),
    /// A caller-chosen path (`--log-file <path>`).
    /// The file always persists.
    Path(Utf8PathBuf),
}

impl TracingGuard {
    pub(crate) fn path(&self) -> Option<&Utf8Path> {
        match self.sink.as_ref()? {
            TraceSink::Temp(file) => Some(file.path()),
            TraceSink::Path(path) => Some(path),
        }
    }

    pub(crate) fn persist(mut self) -> Option<Utf8PathBuf> {
        match self.sink.take()? {
            TraceSink::Temp(file) => file.keep().ok().map(|(_file, path)| path),
            TraceSink::Path(path) => Some(path),
        }
    }
}

/// Whether a tracing layer writes to stderr for this invocation.
///
/// `-v` implies stderr output (the user wants to see logs), `--log-file=-` and
/// `--log` are explicit opt-ins (otherwise `--log` would silently do nothing
/// without also passing `-v`), and `--quiet` suppresses it regardless.
///
/// By default tracing goes only to the log file: stderr is reserved for chrome
/// (progress indicators, tool headers), which keeps `2> chrome.log` clean of
/// tracing noise and leaves the printer free to own ephemeral rows there.
pub(crate) fn logs_to_stderr(
    verbose: u8,
    quiet: bool,
    log_file: Option<&str>,
    log_filter: Option<&str>,
) -> bool {
    !quiet && (verbose > 0 || log_filter.is_some() || log_file.is_some_and(|f| f == "-"))
}

/// Default tracing directives for third-party crates and noisy JP modules.
const REASONABLE_MORE: &[&str] = &[
    "trace",
    "h2=off",
    "hyper_util=off",
    "ignore=off",
    "mio=off",
    "reqwest=off",
    "rustls=off",
    "tokio=off",
    "process_wrap=off",
    "rmcp=off",
    "schematic=off",
    // Keep debug events from the ACP protocol module while suppressing its
    // full SDK message trace dump.
    "jp_llm::provider::anthropic::acp::protocol=debug",
];

/// Build the trace log file filter: JP crates and plugins at `trace`, plus
/// [`REASONABLE_MORE`].
fn file_log_filter() -> String {
    let mut directives = vec![REASONABLE_MORE.join(",")];
    for crate_ in JP_CRATES {
        directives.push(format!("jp_{crate_}=trace"));
    }
    // Plugin stderr and protocol log messages.
    directives.push("plugin=trace".to_owned());
    directives.join(",")
}

pub(crate) fn configure_logging(
    verbose: u8,
    quiet: bool,
    log_format: LogFormat,
    output_format: OutputFormat,
    log_file: Option<&str>,
    log_filter: Option<&str>,
) -> Option<TracingGuard> {
    let (mut level, more) = match verbose {
        0 => (LevelFilter::ERROR, 0),
        1 => (LevelFilter::WARN, 0),
        2 => (LevelFilter::INFO, 0),
        3 => (LevelFilter::DEBUG, 0),
        4 => (LevelFilter::TRACE, 0),
        5 => (LevelFilter::TRACE, 1),
        _ => (LevelFilter::TRACE, 2),
    };

    if quiet {
        level = LevelFilter::OFF;
    }

    // File layer: always captures full trace for post-mortem debugging.
    let file_env_filter = EnvFilter::new(file_log_filter());

    // An explicit `--log-file <path>` pins the trace log to that path;
    // otherwise it goes to a delete-on-drop temp file that is only kept when the
    // run fails or `JP_DEBUG=1` is set. (`-` selects the stderr layer below, not
    // a file path.)
    let (file_writer, sink) = match log_file {
        Some(path) if path != "-" => {
            let file = fs::File::create(path).ok()?;
            (file, TraceSink::Path(Utf8PathBuf::from(path)))
        }
        _ => {
            let file = NamedUtf8TempFile::new().ok()?;
            let writer = file.as_file().try_clone().ok()?;
            (writer, TraceSink::Temp(file))
        }
    };

    let file_layer = fmt::layer()
        .json()
        .with_ansi(false)
        .with_writer(Mutex::new(file_writer))
        .with_filter(file_env_filter);

    let registry = tracing_subscriber::registry().with(file_layer);

    // Stderr layer: only enabled when the user asks for it.
    let log_to_stderr = logs_to_stderr(verbose, quiet, log_file, log_filter);

    if log_to_stderr {
        let mut term_filter: Vec<_> = match more {
            0 => vec!["off".to_owned()],
            1 => vec![REASONABLE_MORE.join(",")],
            _ => vec!["trace".to_owned()],
        };
        for crate_ in JP_CRATES {
            term_filter.push(format!("jp_{crate_}={level}"));
        }
        // Plugin stderr and protocol log messages.
        term_filter.push(format!("plugin={level}"));
        // User-supplied directives come last so they override the baseline
        // for any targets they mention.
        if let Some(directive) = log_filter {
            term_filter.push(directive.to_owned());
        }
        let term_env_filter = EnvFilter::new(term_filter.join(","));

        let use_json = match log_format {
            LogFormat::Json => true,
            LogFormat::Text => false,
            // When stdout is JSON, force stderr logging to JSON too so
            // consumers can parse both streams reliably.
            LogFormat::Auto => output_format.is_json() || !stderr().is_terminal(),
        };

        if use_json {
            let layer = fmt::layer().json().with_ansi(false).with_writer(io::stderr);
            let layer = if level < LevelFilter::DEBUG {
                layer.without_time().boxed()
            } else {
                layer.boxed()
            };
            registry.with(layer.with_filter(term_env_filter)).init();
        } else {
            let format = fmt::format().with_target(more > 0).compact();
            let layer = fmt::layer()
                .event_format(format)
                .with_ansi(true)
                .with_writer(io::stderr);

            if level < LevelFilter::DEBUG {
                registry
                    .with(layer.without_time().with_filter(term_env_filter))
                    .init();
            } else {
                registry.with(layer.with_filter(term_env_filter)).init();
            }
        }
    } else {
        // No stderr layer. Logs go only to the file.
        registry.init();
    }

    Some(TracingGuard { sink: Some(sink) })
}

#[cfg(test)]
#[path = "logging_tests.rs"]
mod tests;
