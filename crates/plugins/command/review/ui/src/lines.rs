//! Lines of a file that a location names in its fragment, as a link to a
//! passage does: `#L42`, or `#L42-L45`.
//!
//! [`Lines::of`] reads the lines an anchor's range reaches into,
//! [`Lines::href`] writes the location of a page with them named,
//! [`Lines::parse`] reads them back from a fragment, and [`Lines::bytes`] finds
//! them in a file's source, for the page to scroll to and highlight.
//!
//! The other fragment a review's location takes is a heading's anchor, which is
//! lowercase (`doc::heading`), so the `L` tells the two apart.

use crate::route::Route;

/// A run of whole lines of a file, numbered from 1, both ends included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lines {
    pub first: u32,
    pub last: u32,
}

impl Lines {
    /// The lines the anchor range `range` reaches into: `3`, `3-5`, or
    /// `3:2-5:4`, which reaches into lines 3 to 5.
    #[must_use]
    pub fn of(range: &str) -> Option<Self> {
        let line = |end: &str| end.split(':').next()?.parse().ok();
        let (first, last) = range.split_once('-').unwrap_or((range, range));

        Self::new(line(first)?, line(last)?)
    }

    /// The lines `first` to `last`, when they are a run of lines: numbered from
    /// 1, and not ending before they start.
    fn new(first: u32, last: u32) -> Option<Self> {
        (first > 0 && first <= last).then_some(Self { first, last })
    }

    /// The fragment naming the lines: `L42`, or `L42-L45`.
    #[must_use]
    pub fn fragment(self) -> String {
        if self.first == self.last {
            return format!("L{}", self.first);
        }

        format!("L{}-L{}", self.first, self.last)
    }

    /// The location of the page `to` with the lines named in its fragment.
    #[must_use]
    pub fn href(self, to: &Route) -> String {
        format!("{}#{}", to.href(), self.fragment())
    }

    /// The lines the fragment `fragment`, read without its `#`, names; `None`
    /// for any other fragment, such as a heading's anchor.
    #[must_use]
    pub fn parse(fragment: &str) -> Option<Self> {
        let line = |end: &str| end.strip_prefix('L')?.parse().ok();
        let (first, last) = fragment.split_once('-').unwrap_or((fragment, fragment));

        Self::new(line(first)?, line(last)?)
    }

    /// The half-open byte range of `source` the lines cover, without the last
    /// line's ending; `None` when `source` has fewer lines.
    ///
    /// Lines are counted as the server counts them (`md_html::Lines`): a line
    /// ends at `\n`, `\r\n`, or a `\r` not followed by `\n`, and text that ends
    /// in a line ending has an empty last line after it.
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
            // The line without an ending is the file's last.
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
