//! Buffered line state for [`TerminalWriter`] while word-wrapping.
//!
//! [`TerminalWriter`]: super::TerminalWriter

use jp_term::{ansi::AnsiState, osc};

use super::splice_escapes;

/// Buffered visible text for the current line, with ANSI escapes stored
/// separately by byte offset.
///
/// Separating escapes from visible text lets the writer measure and split the
/// line at spaces without escapes affecting column width.
/// Every `PendingLine` starts with the terminal in its default state, because
/// preceding lines end with a reset whenever attributes are active.
#[derive(Default)]
pub(super) struct PendingLine {
    /// Visible text without ANSI escapes.
    text: String,

    /// `(offset, code)` pairs ordered by offset; `code` is emitted before the
    /// byte at `offset` in `text`.
    ///
    /// An offset equal to `text.len()` emits `code` at the end of `text`.
    escapes: Vec<(usize, String)>,

    /// Byte offset in `text` of the last breakable space, or `0` if none.
    breakable: usize,
}

/// Result of splitting a [`PendingLine`] at its last breakable space.
///
/// The breakable space itself is omitted from both halves.
pub(super) struct Wrap {
    /// Text before the breakable space, with its ANSI escapes spliced in.
    pub(super) head: String,

    /// ANSI attributes active at the break point.
    pub(super) attrs: AnsiState,

    /// OSC 8 start sequence of the hyperlink active at the break point, if any.
    pub(super) link: Option<String>,

    /// Visible text after the breakable space (without ANSI escapes).
    pub(super) tail: String,

    /// ANSI escapes in `tail`, keyed by byte offset into `tail`.
    pub(super) tail_escapes: Vec<(usize, String)>,
}

impl PendingLine {
    /// Return `true` if the line has no visible text (it may still contain
    /// escapes).
    pub(super) const fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Append visible text.
    pub(super) fn push_str(&mut self, text: &str) {
        self.text.push_str(text);
    }

    /// Append an ANSI escape sequence at the current end of `text`.
    pub(super) fn push_escape(&mut self, code: String) {
        self.escapes.push((self.text.len(), code));
    }

    /// Append `text` along with `escapes` keyed by byte offset into `text`
    /// (ordered by offset).
    pub(super) fn append(&mut self, text: &str, escapes: Vec<(usize, String)>) {
        let start = self.text.len();
        self.escapes.extend(
            escapes
                .into_iter()
                .map(|(offset, code)| (start + offset, code)),
        );
        self.text.push_str(text);
    }

    /// Record the current end of `text` as a break point, just before writing a
    /// breakable space.
    pub(super) const fn mark_breakable(&mut self) {
        self.breakable = self.text.len();
    }

    /// Return `true` if the line contains a breakable space.
    pub(super) const fn can_wrap(&self) -> bool {
        self.breakable > 0
    }

    /// Splice escapes into `text`, return the resulting line, and clear the
    /// buffer.
    pub(super) fn take(&mut self) -> String {
        let line = splice_escapes(&self.text, &self.escapes);
        self.clear();
        line
    }

    /// Split the line at its last breakable space and clear the buffer.
    ///
    /// Escapes at or before the breakable space belong to `head`; escapes after
    /// it are re-anchored to `tail`.
    pub(super) fn wrap(&mut self) -> Wrap {
        let break_offset = self.breakable;
        let tail_start = break_offset + 1;

        let head = splice_escapes(&self.text[..break_offset], &self.escapes);
        let mut attrs = AnsiState::default();
        let mut link = None;
        let mut tail_escapes = Vec::new();
        for (offset, code) in self.escapes.drain(..) {
            if offset <= break_offset {
                // A recorded escape can be a compound sequence (for example, a
                // multi-attribute restore sequence from an earlier wrap), so
                // scan the entire string.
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

    /// Clear buffered text, escapes, and the breakable space offset.
    fn clear(&mut self) {
        self.text.clear();
        self.escapes.clear();
        self.breakable = 0;
    }
}

#[cfg(test)]
#[path = "pending_tests.rs"]
mod tests;
