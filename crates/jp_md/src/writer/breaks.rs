//! Pending line-break requests for [`TerminalWriter`].
//!
//! [`TerminalWriter`]: super::TerminalWriter

use std::{cmp::max, mem};

/// Line breaks requested before the next content.
///
/// Requests take the maximum rather than summing, so a block requesting a blank
/// line after itself followed by a block requesting one before itself produces
/// a single blank line.
#[derive(Default)]
pub struct LineBreaks {
    /// Pending line breaks: `1` ends the current line, `2` also inserts a blank
    /// line.
    count: u8,

    /// Whether the next content is inside a tight list item, clamping blank
    /// lines to a single line break.
    pub in_tight_list_item: bool,
}

impl LineBreaks {
    /// Request at least one line break before the next content.
    pub fn cr(&mut self) {
        self.count = max(self.count, 1);
    }

    /// Request a blank line before the next content.
    pub fn blankline(&mut self) {
        self.count = max(self.count, 2);
    }

    /// Whether a line break is requested and not yet written.
    pub(super) const fn is_pending(&self) -> bool {
        self.count > 0
    }

    /// Return the number of line breaks to write and clear the pending count.
    ///
    /// In a tight list item, a requested blank line is clamped to `1`.
    pub(super) fn take(&mut self) -> u8 {
        let count = mem::take(&mut self.count);
        if self.in_tight_list_item {
            count.min(1)
        } else {
            count
        }
    }
}

#[cfg(test)]
#[path = "breaks_tests.rs"]
mod tests;
