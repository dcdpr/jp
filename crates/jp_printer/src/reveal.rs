//! Typing window rows out a column at a time.
//!
//! A row pushed with a per-column delay is revealed at that pace, after the
//! rows pushed before it.
//! [`Reveal`] tracks how far along the rows are from the time that has passed,
//! not from how often it is asked, so a late redraw catches up instead of
//! slowing the reveal down.

use std::time::{Duration, Instant};

/// How far the reveal of a window's newest rows has got.
#[derive(Debug)]
pub struct Reveal {
    /// Rows at the end of the window not fully revealed yet.
    ///
    /// The oldest of them is the one being revealed; the ones after it are not
    /// drawn.
    pending: usize,

    /// When the row being revealed started.
    since: Instant,
}

impl Default for Reveal {
    fn default() -> Self {
        Self {
            pending: 0,
            since: Instant::now(),
        }
    }
}

impl Reveal {
    /// Rows at the end of the window not fully revealed yet.
    pub const fn pending(&self) -> usize {
        self.pending
    }

    /// Record a row pushed at `now`, revealed over `duration`.
    ///
    /// A row with nothing to reveal and nothing ahead of it is shown at once.
    pub const fn push(&mut self, now: Instant, duration: Duration) {
        if self.pending == 0 {
            if duration.is_zero() {
                return;
            }

            self.since = now;
        }

        self.pending += 1;
    }

    /// Keep the pending rows within the `count` rows the window still holds.
    pub fn clamp(&mut self, count: usize) {
        self.pending = self.pending.min(count);
    }

    /// Move the reveal on to `now`, returning how long the row being revealed
    /// has been going, or `None` once every row is revealed.
    ///
    /// `duration(back)` is how long the row `back` rows from the end of the
    /// window takes to reveal.
    /// Rows whose time has passed by `now` are revealed first; then at most
    /// `backlog` rows wait, older ones are shown whole, and the oldest row left
    /// starts over at `now`.
    pub fn advance(
        &mut self,
        now: Instant,
        backlog: usize,
        duration: impl Fn(usize) -> Duration,
    ) -> Option<Duration> {
        while self.pending > 0 {
            let row = duration(self.pending);
            if now.saturating_duration_since(self.since) < row {
                break;
            }

            self.since += row;
            self.pending -= 1;
        }

        if self.pending > backlog {
            self.pending = backlog;
            self.since = now;
        }

        (self.pending > 0).then(|| now.saturating_duration_since(self.since))
    }
}

#[cfg(test)]
#[path = "reveal_tests.rs"]
mod tests;
