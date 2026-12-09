//! Asking the terminal for its colors.
//!
//! [`Probe::start`] sends the query on a thread of its own, so the run can do
//! other work while the terminal answers, and [`Probe::finish`] records the
//! answer on the printer.
//! Nothing may read keys from the terminal in between: the query has the
//! terminal's echo and line editing off, and a prompt reading keys would take
//! the answer as input.

use std::{
    io::{IsTerminal as _, stdout},
    thread::{self, JoinHandle},
    time::Duration,
};

use jp_printer::{OutputFormat, Printer};
use jp_term::palette::{self, TerminalPalette};
use tracing::debug;

/// How long to wait for the terminal to report its colors.
///
/// A terminal that answers does so within a few milliseconds, and one that
/// cannot answer says so at once by answering the `DA1` query sent after it, so
/// the wait only runs out on a terminal that answers neither, or over a link
/// slower than this.
/// The second case is why it is generous: an answer arriving after the wait
/// gave up is read as typed input by whatever reads the terminal next, a JP
/// prompt or the shell.
const QUERY_TIMEOUT: Duration = Duration::from_secs(1);

/// A query for the colors of the terminal stdout is drawn in, possibly still
/// waiting for its answer.
///
/// Dropping it waits for the answer, so an early return never exits the process
/// with the terminal's echo turned off.
pub(crate) struct Probe(Option<JoinHandle<Option<TerminalPalette>>>);

impl Probe {
    /// Ask the terminal for its colors.
    ///
    /// Asks nothing when the output is not styled or stdout is not a terminal,
    /// since nothing would be drawn on the terminal's background, and nothing
    /// in a background job, which the terminal would stop for changing its
    /// mode.
    pub(crate) fn start(format: OutputFormat) -> Self {
        if !format.is_pretty() || !stdout().is_terminal() || !owns_terminal() {
            return Self(None);
        }

        let handle = thread::Builder::new()
            .name("jp-terminal-colors".to_owned())
            .spawn(query)
            .inspect_err(|error| debug!(%error, "Not asking the terminal for its colors."))
            .ok();

        Self(handle)
    }

    /// Wait for the answer and record it on `printer`.
    ///
    /// Leaves `printer` without colors when the terminal did not answer.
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

/// Whether a terminal whose `COLORTERM` is `colorterm` draws 24-bit color.
///
/// Terminals that draw it announce it with `truecolor` or `24bit`.
/// One that does but says nothing, such as a remote session `COLORTERM` was not
/// passed to, gets the nearest palette colors instead, which it draws
/// correctly.
pub(crate) fn supports_true_color(colorterm: Option<&str>) -> bool {
    colorterm.is_some_and(|value| {
        value.eq_ignore_ascii_case("truecolor") || value.eq_ignore_ascii_case("24bit")
    })
}

/// Whether this process is in the foreground of the terminal stdout is drawn
/// in.
///
/// A job started with `&` is not, and the terminal stops it with `SIGTTOU` when
/// it changes the terminal's mode, as the query does.
#[cfg(unix)]
// qual:allow(unsafe) reason: "tcgetpgrp and getpgrp take no pointers and only read process state"
fn owns_terminal() -> bool {
    // SAFETY: both are POSIX queries without arguments to get wrong; `tcgetpgrp`
    // returns -1 for a descriptor that is not this process's terminal.
    let (foreground, own) = unsafe { (libc::tcgetpgrp(libc::STDOUT_FILENO), libc::getpgrp()) };
    foreground >= 0 && foreground == own
}

/// Windows has no background jobs that the terminal stops.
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
