//! Typewriter pacing.
//!
//! A typewriter task types out at its own per-character delay, its *nominal*
//! pace.
//! [`Pacing`] decides how much faster than nominal the worker has to type to
//! keep the two bounds in [`PacingLimits`]:
//!
//! - a queued task starts typing within `max_latency` of being queued, and
//! - a started task finishes typing within `max_block_duration`.
//!
//! Before each character the worker asks for a [speed] and divides the
//! character's delay by it.
//! The speed is `1` whenever both bounds hold at the nominal pace, so output
//! that keeps up types exactly as configured.
//!
//! Work is measured in time at the nominal pace, so a queue of code (typed at
//! `code_delay`) weighs less than the same number of characters of prose.
//! What a renderer holds back before handing it to the printer, such as the
//! line still being written, never reaches the queue and never counts.
//!
//! A character already being typed finishes at the speed it started with, so a
//! task queued during it can start up to one character's delay past
//! `max_latency`.
//! At the default delays that is a few milliseconds.
//!
//! [speed]: Pacing::speed

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// Bounds on how far typewriter output may fall behind.
///
/// A zero bound is no bound.
/// With both zero, every task types at its nominal pace.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PacingLimits {
    /// Longest a typewriter task waits behind earlier tasks before it starts
    /// typing.
    pub max_latency: Duration,

    /// Longest a typewriter task takes to type out once it has started.
    pub max_block_duration: Duration,
}

/// Identifies a queued typewriter task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BurstId(u64);

/// A typewriter task waiting in the printer's queue.
#[derive(Debug)]
struct Queued {
    /// Identifies the task, so the worker can remove it when it starts.
    id: BurstId,

    /// When the task was queued, which sets its start deadline.
    since: Instant,

    /// The task's typing time at its nominal pace.
    work: Duration,
}

/// The typewriter task the worker is typing.
#[derive(Debug)]
pub struct Head {
    /// Typing time left at the nominal pace.
    remaining: Duration,

    /// When the task has to be finished, if `max_block_duration` bounds it.
    ///
    /// `None` also for a bound too far off for the clock to represent, which is
    /// no bound in practice.
    deadline: Option<Instant>,
}

impl Head {
    /// Account for one character typed at nominal delay `delay`.
    pub const fn advance(&mut self, delay: Duration) {
        self.remaining = self.remaining.saturating_sub(delay);
    }
}

/// The queue of typewriter tasks not yet started, and the limits they are paced
/// against.
#[derive(Debug, Default)]
pub struct Pacing {
    /// The bounds the worker paces against.
    limits: PacingLimits,

    /// The identifier the next queued task gets.
    next_id: u64,

    /// Tasks queued and not yet started, in the order the worker reaches them.
    queued: VecDeque<Queued>,
}

impl Pacing {
    /// Pace against `limits` from now on, including tasks already queued.
    pub const fn set_limits(&mut self, limits: PacingLimits) {
        self.limits = limits;
    }

    /// Record a task queued at `now` that takes `work` to type at its nominal
    /// pace.
    pub fn enqueue(&mut self, now: Instant, work: Duration) -> BurstId {
        let id = BurstId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        self.queued.push_back(Queued {
            id,
            since: now,
            work,
        });
        id
    }

    /// Remove a task from the queue: the worker has reached it.
    pub fn dequeue(&mut self, id: BurstId) {
        if let Some(index) = self.queued.iter().position(|queued| queued.id == id) {
            self.queued.remove(index);
        }
    }

    /// Start typing a task at `now` that takes `work` at its nominal pace.
    pub fn head(&self, now: Instant, work: Duration) -> Head {
        let cap = self.limits.max_block_duration;

        Head {
            remaining: work,
            deadline: if cap.is_zero() {
                None
            } else {
                now.checked_add(cap)
            },
        }
    }

    /// How many times faster than nominal to type `head`'s next character.
    ///
    /// The smallest speed that, held from `now` on, finishes `head` by its
    /// deadline and starts every queued task within `max_latency` of being
    /// queued.
    /// Never below `1`, and infinite once a deadline has passed.
    ///
    /// Holding the speed this returns keeps it constant: the work left and the
    /// time left shrink in proportion.
    /// It changes only when a task is queued, a task starts, or the worker
    /// falls behind or gets ahead of it.
    pub fn speed(&self, now: Instant, head: &Head) -> f64 {
        let mut speed = 1.0_f64;

        if let Some(deadline) = head.deadline {
            speed = speed.max(ratio(
                head.remaining,
                deadline.saturating_duration_since(now),
            ));
        }

        if self.limits.max_latency.is_zero() {
            return speed;
        }

        let mut ahead = head.remaining;
        for queued in &self.queued {
            // A deadline past what the clock can represent bounds nothing.
            if let Some(deadline) = queued.since.checked_add(self.limits.max_latency) {
                speed = speed.max(ratio(ahead, deadline.saturating_duration_since(now)));
            }
            ahead = ahead.saturating_add(queued.work);
        }

        speed
    }
}

/// A nominal `delay` typed at `speed` times its pace.
pub fn scaled(delay: Duration, speed: f64) -> Duration {
    // At the nominal pace the delay is returned as given, rather than rounded
    // through `f64`.
    if speed <= 1.0 {
        return delay;
    }

    if speed.is_infinite() {
        return Duration::ZERO;
    }

    delay.div_f64(speed)
}

/// The speed that does `work` (at the nominal pace) in `left`.
fn ratio(work: Duration, left: Duration) -> f64 {
    if work.is_zero() {
        return 0.0;
    }

    if left.is_zero() {
        return f64::INFINITY;
    }

    work.as_secs_f64() / left.as_secs_f64()
}

#[cfg(test)]
#[path = "pacing_tests.rs"]
mod tests;
