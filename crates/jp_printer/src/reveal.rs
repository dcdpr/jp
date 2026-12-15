//! Column-by-column reveal clock for window rows.
//!
//! Rows pushed with a per-column delay are revealed sequentially at that pace.
//! [`Reveal`] tracks progress from elapsed wall-clock time rather than redraw
//! count, so a late redraw catches up instead of slowing the reveal.

use std::time::{Duration, Instant};

/// Tracks reveal progress for the newest rows in a window.
#[derive(Debug)]
pub struct Reveal {
    /// Number of trailing rows not yet fully revealed.
    ///
    /// The oldest pending row is currently being revealed; newer rows wait
    /// behind it.
    pending: usize,

    /// Timestamp when the current row began revealing.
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
    /// Number of trailing rows not yet fully revealed.
    pub const fn pending(&self) -> usize {
        self.pending
    }

    /// Enqueue a row pushed at `now` that takes `duration` to reveal.
    ///
    /// If no rows are pending and `duration` is zero, the row is shown
    /// immediately without entering the pending queue.
    pub const fn push(&mut self, now: Instant, duration: Duration) {
        if self.pending == 0 {
            if duration.is_zero() {
                return;
            }

            self.since = now;
        }

        self.pending += 1;
    }

    /// Clamp the pending count to the `count` rows still retained in the
    /// window.
    pub fn clamp(&mut self, count: usize) {
        self.pending = self.pending.min(count);
    }

    /// Advance the reveal clock to `now`, returning the elapsed reveal time for
    /// the active row, or `None` once all rows are fully revealed.
    ///
    /// `duration(from_end)` returns the total reveal duration for the row at
    /// 1-based offset `from_end` from the end of the buffer.
    /// Rows whose reveal duration has elapsed by `now` complete first.
    /// If more than `max_pending` rows remain pending, excess older rows are
    /// revealed immediately and the oldest remaining pending row restarts its
    /// reveal at `now`.
    pub fn advance(
        &mut self,
        now: Instant,
        max_pending: usize,
        duration: impl Fn(usize) -> Duration,
    ) -> Option<Duration> {
        while self.pending > 0 {
            let row_duration = duration(self.pending);
            if now.saturating_duration_since(self.since) < row_duration {
                break;
            }

            self.since += row_duration;
            self.pending -= 1;
        }

        // A zero-duration row left at the front by the cap is returned as the
        // active row and drawn whole; zero-duration rows behind it are drained
        // by the next call, one redraw later.
        if self.pending > max_pending {
            self.pending = max_pending;
            self.since = now;
        }

        (self.pending > 0).then(|| now.saturating_duration_since(self.since))
    }
}

#[cfg(test)]
#[path = "reveal_tests.rs"]
mod tests;
