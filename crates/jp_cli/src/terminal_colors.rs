//! Startup detection of the terminal's foreground and background colors.
//!
//! [`Probe::start`] runs the OSC 10/11 query on a background thread so startup
//! work can proceed concurrently, and [`Probe::finish`] records the detected
//! [`TerminalPalette`] on the [`Printer`].
//!
//! Nothing may read from the terminal between `start` and `finish`: the query
//! disables echo and canonical mode while waiting for the reply, so an
//! interactive prompt would consume the escape-sequence response as keystrokes.

use std::{
    io::{IsTerminal as _, stdout},
    thread::{self, JoinHandle},
    time::Duration,
};

use jp_printer::{OutputFormat, Printer};
use jp_term::palette::{self, TerminalPalette};
use tracing::debug;

/// Maximum time to wait for the terminal's OSC 10/11 color response.
///
/// Supporting terminals respond within a few milliseconds, and non-supporting
/// terminals respond immediately to the trailing `DA1` query.
/// The timeout is only hit on terminals that ignore both queries or over a slow
/// remote link.
/// A generous timeout prevents a late response from leaking into the terminal
/// input buffer and being read by a JP prompt or the shell.
const QUERY_TIMEOUT: Duration = Duration::from_secs(1);

/// In-flight terminal color query for stdout.
///
/// Dropping the probe joins the background thread so an early return never
/// exits the process while the terminal still has echo disabled.
pub(crate) struct Probe(Option<JoinHandle<Option<TerminalPalette>>>);

impl Probe {
    /// Start querying the terminal for its foreground and background colors.
    ///
    /// Returns an inert probe without querying when output is unstyled, stdout
    /// is not a terminal, or the process is not in the terminal's foreground
    /// process group (changing terminal mode from a background job triggers
    /// `SIGTTOU`).
    pub(crate) fn start(format: OutputFormat) -> Self {
        if !format.is_pretty() || !stdout().is_terminal() || !owns_terminal() {
            return Self(None);
        }

        let handle = thread::Builder::new()
            .name("jp-terminal-colors".to_owned())
            .spawn(query)
            .inspect_err(|error| debug!(%error, "Failed to spawn terminal color probe thread."))
            .ok();

        Self(handle)
    }

    /// Wait for the color query to complete and record the palette on
    /// `printer`.
    ///
    /// Leaves `printer` without a palette if the terminal did not respond.
    pub(crate) fn finish(mut self, printer: &Printer) {
        if let Some(palette) = self.wait() {
            printer.set_terminal_palette(palette);
        }
    }

    fn wait(&mut self) -> Option<TerminalPalette> {
        self.0.take()?.join().ok().flatten()
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.wait();
    }
}

/// Return `true` if `colorterm` (the `COLORTERM` environment variable)
/// indicates 24-bit RGB color support (`truecolor` or `24bit`).
///
/// If a true-color terminal omits `COLORTERM` (for example, an SSH session that
/// did not forward the variable), JP falls back to the nearest 256-color
/// palette entry, which renders safely on both 256-color and true-color
/// terminals.
pub(crate) fn supports_true_color(colorterm: Option<&str>) -> bool {
    colorterm.is_some_and(|value| {
        value.eq_ignore_ascii_case("truecolor") || value.eq_ignore_ascii_case("24bit")
    })
}

/// Return `true` if this process is in the foreground process group of stdout's
/// terminal.
///
/// Background jobs (started with `&`) are stopped with `SIGTTOU` if they modify
/// terminal attributes.
#[cfg(unix)]
// qual:allow(unsafe) reason: "tcgetpgrp and getpgrp take no pointers and only read process state"
fn owns_terminal() -> bool {
    // SAFETY: `tcgetpgrp` and `getpgrp` take no pointers; `tcgetpgrp` returns
    // -1 if the descriptor is not a controlling terminal.
    let (foreground, own) = unsafe { (libc::tcgetpgrp(libc::STDOUT_FILENO), libc::getpgrp()) };
    foreground >= 0 && foreground == own
}

/// Windows has no POSIX job-control `SIGTTOU` stops for background processes.
#[cfg(not(unix))]
const fn owns_terminal() -> bool {
    true
}

fn query() -> Option<TerminalPalette> {
    palette::detect(QUERY_TIMEOUT)
        .inspect(|palette| debug!(?palette, "Terminal reported its colors."))
        .inspect_err(|error| debug!(%error, "Terminal did not report its colors."))
        .ok()
}

#[cfg(test)]
#[path = "terminal_colors_tests.rs"]
mod tests;
