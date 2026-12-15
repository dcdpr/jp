//! The line a [`TerminalWriter`] holds back until it ends or wraps.
//!
//! [`TerminalWriter`]: super::TerminalWriter

use jp_term::{ansi::AnsiState, osc};

use super::splice_escapes;

/// The visible text of the line being written, with the escapes interleaved in
/// it held apart by byte offset.
///
/// Holding the escapes apart lets the line be measured and split at a space
/// without the escapes counting toward its width.
/// The terminal is in its default state where a pending line starts: every line
/// before it ends with a reset when attributes are active.
#[derive(Default)]
pub(super) struct PendingLine {
    /// The visible text.
    text: String,

    /// `(offset, code)` pairs, ordered by offset: `code` is emitted just before
    /// the byte at `offset` in `text`.
    ///
    /// An offset equal to the size of `text` places `code` after it.
    escapes: Vec<(usize, String)>,

    /// Byte offset in `text` of the last space the line can break at, or `0`
    /// when it has none.
    breakable: usize,
}

/// A [`PendingLine`] split at its last breakable space, which belongs to
/// neither half.
pub(super) struct Wrap {
    /// The text before the space, with its escapes in place.
    pub(super) head: String,

    /// The attributes active at the space.
    pub(super) attrs: AnsiState,

    /// The start sequence of the hyperlink open at the space, if any.
    pub(super) link: Option<String>,

    /// The visible text after the space.
    pub(super) tail: String,

    /// The escapes recorded in `tail`, by byte offset into it.
    pub(super) tail_escapes: Vec<(usize, String)>,
}

impl PendingLine {
    /// Whether the line holds no visible text, though it may hold escapes.
    pub(super) const fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Append visible text.
    pub(super) fn push_str(&mut self, text: &str) {
        self.text.push_str(text);
    }

    /// Record `code` at the end of the line, after everything recorded so far.
    pub(super) fn push_escape(&mut self, code: String) {
        self.escapes.push((self.text.len(), code));
    }

    /// Append `text` with the escapes recorded in it, given by byte offset into
    /// `text` and ordered by offset.
    pub(super) fn append(&mut self, text: &str, escapes: Vec<(usize, String)>) {
        let start = self.text.len();
        self.escapes.extend(
            escapes
                .into_iter()
                .map(|(offset, code)| (start + offset, code)),
        );
        self.text.push_str(text);
    }

    /// Mark the end of the line as a place it can break, before the space
    /// written there.
    pub(super) const fn mark_breakable(&mut self) {
        self.breakable = self.text.len();
    }

    /// Whether the line has a space it can break at.
    pub(super) const fn can_wrap(&self) -> bool {
        self.breakable > 0
    }

    /// Return the line with its escapes in place, leaving it empty.
    pub(super) fn take(&mut self) -> String {
        let line = splice_escapes(&self.text, &self.escapes);
        self.clear();
        line
    }

    /// Split the line at its last breakable space, leaving it empty.
    ///
    /// An escape recorded at the space belongs to the head; one recorded after
    /// it belongs to the tail.
    pub(super) fn wrap(&mut self) -> Wrap {
        let at = self.breakable;
        let tail_start = at + 1;

        let head = splice_escapes(&self.text[..at], &self.escapes);
        let mut attrs = AnsiState::default();
        let mut link = None;
        let mut tail_escapes = Vec::new();
        for (offset, code) in self.escapes.drain(..) {
            if offset <= at {
                // A recorded escape can be a compound sequence, such as the
                // restore a previous wrap recorded with one escape per active
                // attribute, so the whole string is scanned.
                attrs.update_from_str(&code);
                link = osc::hyperlink_after(&code, link);
            } else {
                tail_escapes.push((offset - tail_start, code));
            }
        }
        let tail = self.text.get(tail_start..).unwrap_or_default().to_owned();
        self.clear();

        Wrap {
            head,
            attrs,
            link,
            tail,
            tail_escapes,
        }
    }

    /// Empty the line of text and escapes, and forget its breakable space.
    fn clear(&mut self) {
        self.text.clear();
        self.escapes.clear();
        self.breakable = 0;
    }
}

#[cfg(test)]
#[path = "pending_tests.rs"]
mod tests;
