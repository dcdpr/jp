//! URL line-range fragments (`#L42`, `#L42-L45`) and source byte lookup.
//!
//! [`Lines`] converts between anchor line ranges ([`Lines::from_range`]), URL
//! fragments ([`Lines::fragment`], [`Lines::from_fragment`], [`Lines::href`]),
//! and UTF-8 source byte ranges ([`Lines::bytes`]).
//!
//! Heading anchors are always lowercase (`doc::heading`), so the uppercase `L`
//! prefix distinguishes line fragments from heading anchors.

use crate::route::Route;

/// An inclusive 1-based range of whole line numbers (`first..=last`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lines {
    pub first: u32,
    pub last: u32,
}

impl Lines {
    /// Parse the line bounds covered by an anchor `range` (`"3"`, `"3-5"`, or
    /// `"3:2-5:4"`), discarding column numbers.
    #[must_use]
    pub fn from_range(range: &str) -> Option<Self> {
        let line = |end: &str| end.split(':').next()?.parse().ok();
        let (first, last) = range.split_once('-').unwrap_or((range, range));

        Self::new(line(first)?, line(last)?)
    }

    fn new(first: u32, last: u32) -> Option<Self> {
        (first > 0 && first <= last).then_some(Self { first, last })
    }

    /// Format the range as a URL fragment without `#` (`"L42"` or `"L42-L45"`).
    #[must_use]
    pub fn fragment(self) -> String {
        if self.first == self.last {
            return format!("L{}", self.first);
        }

        format!("L{}-L{}", self.first, self.last)
    }

    /// Format `to` with this line range appended as a URL fragment.
    #[must_use]
    pub fn href(self, to: &Route) -> String {
        format!("{}#{}", to.href(), self.fragment())
    }

    /// Parse a line fragment without its leading `#` (`"L42"` or `"L42-L45"`),
    /// returning `None` for heading anchors or invalid syntax.
    #[must_use]
    pub fn from_fragment(fragment: &str) -> Option<Self> {
        let line = |end: &str| end.strip_prefix('L')?.parse().ok();
        let (first, last) = fragment.split_once('-').unwrap_or((fragment, fragment));

        Self::new(line(first)?, line(last)?)
    }

    /// Return the half-open UTF-8 byte range in `source` covering these lines,
    /// excluding the last line's line ending, or `None` if `source` has fewer
    /// than `self.last` lines.
    ///
    /// Matches `md_html::Lines` line-counting rules: lines end at `\n`, `\r\n`,
    /// or standalone `\r`, and a trailing line ending produces a final empty
    /// line.
    #[must_use]
    pub fn bytes(self, source: &str) -> Option<[usize; 2]> {
        let mut start = None;
        let mut offset = 0;
        for number in 1..=self.last {
            let rest = source.get(offset..)?;
            let (size, ending) = match rest.find(['\n', '\r']) {
                Some(index) if rest[index..].starts_with("\r\n") => (index, 2),
                Some(index) => (index, 1),
                None => (rest.len(), 0),
            };
            if number == self.first {
                start = Some(offset);
            }
            if number == self.last {
                return Some([start?, offset + size]);
            }
            // Reached EOF before `self.last`.
            if ending == 0 {
                return None;
            }
            offset += size + ending;
        }

        None
    }
}

#[cfg(test)]
#[path = "lines_tests.rs"]
mod tests;
