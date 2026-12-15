//! Status row shown while a markdown block is buffered for formatting.
//!
//! Tables, list items, indented code blocks, and HTML blocks are printed only
//! once complete, so a long block streaming in slowly leaves the terminal quiet
//! for seconds.
//! [`FormattingIndicator`] claims a status row while a block is buffered; once
//! `style.streaming.formatting.delay_secs` elapses, it displays `⏱
//! Formatting… 4.2s (table, 14 rows)`.

use std::{sync::Arc, time::Duration};

use jp_config::style::streaming::ProgressConfig;
use jp_md::buffer::HeldBlock;
use jp_printer::{Printer, RegionStyle, StatusRegion};

/// Shows how long the markdown buffer has been buffering a block.
pub(super) struct FormattingIndicator {
    printer: Arc<Printer>,
    config: ProgressConfig,
    region: StatusRegion,
    /// Last block reported to `region`, used to avoid redundant detail updates.
    held: Option<HeldBlock>,
}

impl FormattingIndicator {
    pub(super) fn new(printer: Arc<Printer>, config: ProgressConfig) -> Self {
        Self {
            printer,
            config,
            region: StatusRegion::inert(),
            held: None,
        }
    }

    /// Returns `true` if a status region is claimed (whether or not its delay
    /// has elapsed).
    pub(super) const fn is_active(&self) -> bool {
        self.region.is_active()
    }

    /// Returns `true` if a status region is claimed and its display delay is at
    /// most `max_delay`.
    pub(super) fn shows_within(&self, max_delay: Duration) -> bool {
        self.is_active() && Duration::from_secs(u64::from(self.config.delay_secs)) <= max_delay
    }

    /// Updates the indicator for the block currently buffered by the markdown
    /// buffer.
    ///
    /// Starts the timer when a block is first buffered and keeps it running
    /// while the block remains buffered.
    /// Passing `None` releases the status row.
    pub(super) fn update(&mut self, held: Option<HeldBlock>) {
        let Some(held) = held.filter(|_| self.config.show) else {
            self.release();
            return;
        };

        if !self.region.is_active() {
            self.region = self.printer.status_region(RegionStyle::new(
                Duration::from_secs(u64::from(self.config.delay_secs)),
                Duration::from_millis(u64::from(self.config.interval_ms)),
                |secs, detail| match detail {
                    Some(detail) => format!("⏱ Formatting… {secs:.1}s ({detail})"),
                    None => format!("⏱ Formatting… {secs:.1}s"),
                },
            ));
        }

        if self.held == Some(held) {
            return;
        }
        self.held = Some(held);
        if let Some(detail) = describe(held) {
            self.region.set_detail(detail);
        }
    }

    /// Releases the status row and erases it if visible.
    pub(super) fn release(&mut self) {
        self.region.release();
        self.held = None;
    }
}

/// Formats a short description of `held` for the status row, or returns `None`
/// for unrecognized block variants.
fn describe(held: HeldBlock) -> Option<String> {
    Some(match held {
        HeldBlock::Table { rows: 1 } => "table, 1 row".to_owned(),
        HeldBlock::Table { rows } => format!("table, {rows} rows"),
        HeldBlock::ListItem => "list item".to_owned(),
        HeldBlock::IndentedCode => "code block".to_owned(),
        HeldBlock::Html => "HTML block".to_owned(),
        _ => return None,
    })
}

#[cfg(test)]
#[path = "formatting_tests.rs"]
mod tests;
