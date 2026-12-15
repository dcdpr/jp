//! Typewriter pacing.
//!
//! Each typewriter task has a per-character delay (its *nominal* pace).
//! [`Pacing`] computes a speed multiplier that keeps output within the two
//! bounds in [`PacingLimits`]:
//!
//! - Every queued task starts typing within `max_latency` of being enqueued.
//! - Every active task finishes typing within `max_block_duration`.
//!
//! Before each character, the worker queries [`Pacing::speed`] and divides the
//! character's delay by the returned multiplier.
//! When both bounds are satisfied at nominal pace, the multiplier is `1.0` so
//! output types at its configured delay.
//!
//! Work is measured as nominal typing duration, so code (typed at `code_delay`)
//! weighs less than the same number of prose characters.
//! Content buffered by a renderer before reaching the printer is not queued and
//! does not count toward the backlog.
//!
//! A character already being typed finishes at the speed it started with, so a
//! task enqueued mid-character can start up to one character delay past
//! `max_latency` (a few milliseconds at default delays).

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// Bounds on how far typewriter output may fall behind.
///
/// A zero duration disables that bound.
/// When both bounds are zero, every task types at its nominal pace.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PacingLimits {
    /// Maximum time a queued typewriter task waits before it starts typing.
    pub max_latency: Duration,

    /// Maximum time a single typewriter task takes to finish once started.
    pub max_block_duration: Duration,
}

/// Identifies a queued typewriter task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BurstId(u64);

/// A typewriter task waiting in the pacing queue.
#[derive(Debug)]
struct Queued {
    /// Unique identifier for removing this entry when the worker starts it.
    id: BurstId,

    /// Enqueue timestamp used to compute the task's start deadline.
    enqueued_at: Instant,

    /// Typing duration at the task's nominal pace.
    work: Duration,
}

/// The typewriter task currently being typed by the worker.
#[derive(Debug)]
pub struct Head {
    /// Remaining typing duration at the nominal pace.
    remaining: Duration,

    /// Completion deadline derived from `max_block_duration`, or `None` when
    /// unbounded (or when adding the bound overflows `Instant`).
    deadline: Option<Instant>,
}

impl Head {
    /// Subtracts one character's nominal `delay` from remaining work.
    pub const fn advance(&mut self, delay: Duration) {
        self.remaining = self.remaining.saturating_sub(delay);
    }
}

/// Queue of pending typewriter tasks and the pacing limits applied to them.
#[derive(Debug, Default)]
pub struct Pacing {
    /// Active latency and block-duration bounds.
    limits: PacingLimits,

    /// Monotonically increasing counter for assigning [`BurstId`]s.
    next_id: u64,

    /// Pending typewriter tasks in FIFO worker order.
    queued: VecDeque<Queued>,
}

impl Pacing {
    /// Updates the pacing limits, applying immediately to already-queued tasks.
    pub const fn set_limits(&mut self, limits: PacingLimits) {
        self.limits = limits;
    }

    /// Enqueues a task arriving at `now` with `work` nominal typing duration.
    pub fn enqueue(&mut self, now: Instant, work: Duration) -> BurstId {
        let id = BurstId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        self.queued.push_back(Queued {
            id,
            enqueued_at: now,
            work,
        });
        id
    }

    /// Removes a task from the pacing queue once the worker begins processing
    /// it.
    pub fn dequeue(&mut self, id: BurstId) {
        if let Some(index) = self.queued.iter().position(|queued| queued.id == id) {
            self.queued.remove(index);
        }
    }

    /// Creates a [`Head`] for a task starting at `now` with `work` nominal
    /// typing duration.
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

    /// Returns the speed multiplier for `head`'s next character.
    ///
    /// Computes the smallest multiplier (>= `1.0`) that finishes `head` by its
    /// deadline and starts every queued task within `max_latency` of its
    /// enqueue time.
    /// Returns `f64::INFINITY` once any deadline has passed.
    ///
    /// Holding the returned multiplier keeps it constant as remaining work and
    /// remaining time shrink in proportion.
    /// The multiplier changes only when a task is enqueued, a task starts, or
    /// actual typing drifts from the target pace.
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
            // Ignore deadlines that overflow `Instant`.
            if let Some(deadline) = queued.enqueued_at.checked_add(self.limits.max_latency) {
                speed = speed.max(ratio(ahead, deadline.saturating_duration_since(now)));
            }
            ahead = ahead.saturating_add(queued.work);
        }

        speed
    }
}

/// Scales a nominal `delay` by `speed`, returning `delay` unchanged for `speed
/// <= 1.0` and [`Duration::ZERO`] for infinite speed.
pub fn scaled(delay: Duration, speed: f64) -> Duration {
    // Return `delay` directly at nominal pace to avoid floating-point rounding.
    if speed <= 1.0 {
        return delay;
    }

    if speed.is_infinite() {
        return Duration::ZERO;
    }

    delay.div_f64(speed)
}

/// Returns the speed multiplier needed to complete `work` within `remaining`.
fn ratio(work: Duration, remaining: Duration) -> f64 {
    if work.is_zero() {
        return 0.0;
    }

    if remaining.is_zero() {
        return f64::INFINITY;
    }

    work.as_secs_f64() / remaining.as_secs_f64()
}

#[cfg(test)]
#[path = "pacing_tests.rs"]
mod tests;
