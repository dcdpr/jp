//! The rolling window of source output a region shows above its status row.
//!
//! A [`LineSink`] pushes a source's lines into a [`WindowBuffer`] shared with
//! the worker, which draws the buffer's tail when it paints the region.

use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use jp_term::{sanitize::visible_sgr, width::display_width};
use parking_lot::Mutex;

use super::{RegionCommand, RegionRef, escape_end};
use crate::reveal::Reveal;

/// SGR reset, appended to a filtered line that left an attribute open so child
/// styling cannot bleed into the region's own rows.
const SGR_RESET: &str = "\x1b[0m";

/// Lines a region's window buffer holds before evicting its oldest.
///
/// An upper bound rather than the window's height: the height is re-resolved on
/// every draw, and a buffer sized for the terminal as it was at claim time
/// would come up short after the window grew.
pub(super) const WINDOW_CAPACITY: usize = 256;

/// The rolling window a region's sources push into, shared with the worker.
///
/// Lines land here directly rather than travelling as commands.
/// The printer's command channel is unbounded, so a queued line is memory that
/// grows for as long as the worker is parked — inside a typewriter sleep, or
/// suspended for a prompt or an external editor — and a child that floods
/// during one of those pauses would queue every line it wrote.
/// A shared buffer bounds that to its capacity whatever the worker is doing.
#[derive(Debug, Default)]
pub struct WindowBuffer {
    /// The most recent lines, oldest first.
    pub(super) lines: VecDeque<WindowLine>,

    /// How far typing out the newest lines has got.
    reveal: Reveal,
}

impl WindowBuffer {
    /// Add a line typed out `delay` per column, evicting the oldest once the
    /// buffer is full.
    pub(super) fn push(&mut self, label: Arc<str>, line: &str, delay: Duration) {
        let line = WindowLine {
            label,
            text: filter_line(line),
            delay,
        };
        self.reveal.push(Instant::now(), line.duration());
        self.lines.push_back(line);

        while self.lines.len() > WINDOW_CAPACITY {
            self.lines.pop_front();
        }
        self.reveal.clamp(self.lines.len());
    }

    /// Whether a line is still being typed out.
    pub(super) const fn is_revealing(&self) -> bool {
        self.reveal.pending() > 0
    }

    /// Move the reveal on to `now`, with at most `backlog` lines waiting.
    ///
    /// Returns how many lines, from the oldest, are drawn: every revealed line
    /// and the one being revealed.
    /// When a line is being revealed, also returns how many of its columns are
    /// shown.
    pub(super) fn shown(&mut self, now: Instant, backlog: usize) -> (usize, Option<usize>) {
        let count = self.lines.len();
        let lines = &self.lines;
        let elapsed = self
            .reveal
            .advance(now, backlog, |back| lines[count - back].duration());

        let Some(elapsed) = elapsed else {
            return (count, None);
        };

        let current = count - self.reveal.pending();
        (
            current + 1,
            Some(self.lines[current].columns_after(elapsed)),
        )
    }
}

/// Pushes one source's output into a region's rolling window.
///
/// Cloneable, so a producer can hand copies around; the source stays open until
/// the last clone drops.
#[derive(Debug, Clone)]
pub struct LineSink {
    /// The window shared with the worker; `None` when the region is inert.
    pub(super) buffer: Option<Arc<Mutex<WindowBuffer>>>,

    /// Whether a refresh is already on its way to the worker.
    pub(super) refresh: Arc<AtomicBool>,

    /// The channel a refresh is raised on, and the claim it refers to.
    pub(super) region: Option<RegionRef>,

    /// The name this source's lines are labelled with.
    pub(super) label: Arc<str>,
}

impl LineSink {
    /// Add a line to the region's window.
    ///
    /// The line is filtered down to styling, bounded to the terminal's width
    /// when it is drawn, and evicted once newer lines push it out.
    /// Pushing never blocks and never waits on the display: a source that
    /// out-runs the terminal loses its oldest lines, which are the ones the
    /// window would have dropped anyway.
    ///
    /// A burst raises at most one redraw between the worker's wakeups, so a
    /// thousand lines cost one command rather than a thousand sitting in front
    /// of the next persistent write.
    pub fn push(&self, line: impl Into<String>) {
        self.push_typed(line, Duration::ZERO);
    }

    /// Add a line to the region's window, typed out `delay` per column after
    /// the lines pushed before it.
    ///
    /// The window shows the lines up to the one being typed out.
    /// At most as many lines as the window has rows wait their turn: older ones
    /// are shown whole.
    /// A zero `delay` shows the line whole, as [`Self::push`] does.
    pub fn push_typed(&self, line: impl Into<String>, delay: Duration) {
        let (Some(buffer), Some(region)) = (&self.buffer, &self.region) else {
            return;
        };

        buffer
            .lock()
            .push(Arc::clone(&self.label), &line.into(), delay);

        if !self.refresh.swap(true, Ordering::Release) {
            region.send(RegionCommand::Refresh { id: region.id });
        }
    }
}

/// One line held in a region's rolling window.
#[derive(Debug)]
pub(super) struct WindowLine {
    /// The source that pushed it.
    pub(super) label: Arc<str>,

    /// The line, already filtered down to styling.
    pub(super) text: String,

    /// How long each column takes to reveal; zero shows the line whole.
    pub(super) delay: Duration,
}

impl WindowLine {
    /// How long the whole line takes to reveal.
    pub(super) fn duration(&self) -> Duration {
        let columns = u32::try_from(display_width(&self.text)).unwrap_or(u32::MAX);
        self.delay.saturating_mul(columns)
    }

    /// Columns revealed `elapsed` into the line's reveal.
    pub(super) fn columns_after(&self, elapsed: Duration) -> usize {
        if self.delay.is_zero() {
            return display_width(&self.text);
        }

        usize::try_from(elapsed.as_nanos() / self.delay.as_nanos()).unwrap_or(usize::MAX)
    }
}

/// Reduce a pushed line to styling, dropping everything that could move the
/// cursor or repaint the screen.
///
/// Region content comes from a child process JP did not write, so only SGR
/// survives: colours, bold, italic, underline.
/// Conceal (`SGR 8`) is dropped from the parameter list because text the reader
/// cannot see has no place in a preview.
/// Every other escape family — cursor movement, erasure, OSC, DCS — and every
/// bare control byte goes, since a child emitting `\x1b[2J` would wipe the
/// screen and one emitting cursor movement would corrupt the worker's own row
/// accounting.
///
/// A line that leaves an attribute open is closed with a reset, so child
/// styling cannot bleed into the rows below it.
pub(super) fn filter_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut styled = false;
    let mut rest = line;

    while !rest.is_empty() {
        let text_end = rest.find('\x1b').unwrap_or(rest.len());
        if text_end > 0 {
            out.extend(rest[..text_end].chars().filter(|c| !c.is_control()));
            rest = &rest[text_end..];
            continue;
        }

        let end = escape_end(rest);
        if let Some(sgr) = visible_sgr(&rest[..end]) {
            out.push_str(&sgr);
            styled = true;
        }
        rest = &rest[end..];
    }

    if styled {
        out.push_str(SGR_RESET);
    }

    out
}
