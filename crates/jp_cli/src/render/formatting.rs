//! The status row shown while a block of the response is held back for
//! formatting.
//!
//! A table, a list item, or an HTML block is printed only once it is complete,
//! so a long one streaming in slowly leaves nothing new on screen for seconds.
//! [`FormattingIndicator`] claims a status row for the time a block is held,
//! which appears once `style.streaming.formatting.delay_secs` has passed and
//! reads `⏱ Formatting… 4.2s (table, 14 rows)`.

use std::{sync::Arc, time::Duration};

use jp_config::style::streaming::ProgressConfig;
use jp_md::buffer::HeldBlock;
use jp_printer::{Printer, RegionStyle, StatusRegion};

/// Shows how long the markdown buffer has held a block back.
pub(super) struct FormattingIndicator {
    /// Claims the status row.
    printer: Arc<Printer>,

    /// Whether the row shows, its delay, and its tick.
    config: ProgressConfig,

    /// The claimed row, inert while nothing is held.
    region: StatusRegion,

    /// The held block the row describes, so an unchanged one is not sent again
    /// for every chunk.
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

    /// Whether a row is claimed, shown yet or not.
    pub(super) const fn is_active(&self) -> bool {
        self.region.is_active()
    }

    /// Whether a row is claimed that shows within `within` of its claim.
    pub(super) fn covers(&self, within: Duration) -> bool {
        self.is_active() && Duration::from_secs(u64::from(self.config.delay_secs)) <= within
    }

    /// Track what the buffer holds after a chunk.
    ///
    /// The row's clock starts when a block is first held and keeps running
    /// while it stays held; `None` releases the row.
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

    /// Release the row, erasing it if it is on screen.
    pub(super) fn release(&mut self) {
        self.region.release();
        self.held = None;
    }
}

/// The row's detail for a held block, or `None` for a kind of block this
/// renderer does not know a name for.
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
