//! The line breaks a [`TerminalWriter`] writes before its next content.
//!
//! [`TerminalWriter`]: super::TerminalWriter

use std::{cmp::max, mem};

/// Line breaks requested before the next content.
///
/// Requests do not add up: the largest one is kept, so a block that asks for a
/// blank line after itself and the next block that asks for one before itself
/// leave a single blank line between them.
#[derive(Default)]
pub struct LineBreaks {
    /// The line breaks requested: `1` ends the line, `2` also leaves a blank
    /// line.
    count: u8,

    /// Whether the next content is in a tight list item, where a blank line is
    /// written as a single line break.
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

    /// Return the number of line breaks to write, and clear the request.
    ///
    /// In a tight list item, a requested blank line counts as one line break.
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
