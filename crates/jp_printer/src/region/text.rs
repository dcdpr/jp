//! Row text for status regions: filtering pushed source lines and truncating
//! rows to the terminal width.
//!
//! Both `filter_line` and `truncate_row` treat ANSI escape sequences as
//! zero-width units that are kept or dropped whole.

use jp_term::{
    sanitize::visible_sgr,
    width::{display_width, prefix_end_for_width},
};

/// SGR reset, appended to a filtered line that left an attribute open so child
/// styling cannot bleed into the region's own rows.
const SGR_RESET: &str = "\x1b[0m";

/// Reduce a pushed line to styling, dropping everything that could move the
/// cursor or repaint the screen.
///
/// Region content comes from a child process JP did not write, so only SGR
/// survives: colours, bold, italic, underline.
/// Conceal (`SGR 8`) is dropped from the parameter list because text the reader
/// cannot see has no place in a preview.
/// Every other escape family (cursor movement, erasure, OSC, DCS) and every
/// bare control byte is stripped, since a child emitting `\x1b[2J` would wipe
/// the screen and one emitting cursor movement would corrupt the worker's row
/// accounting.
///
/// A line that leaves an attribute open is closed with a reset, so child
/// styling cannot bleed into the rows below it.
pub(super) fn filter_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut styled = false;
    let mut rest = line;

    while !rest.is_empty() {
        let text_end = rest.find('\x1b').unwrap_or(rest.len());
        if text_end > 0 {
            out.extend(rest[..text_end].chars().filter(|c| !c.is_control()));
            rest = &rest[text_end..];
            continue;
        }

        let end = escape_end(rest);
        if let Some(sgr) = visible_sgr(&rest[..end]) {
            out.push_str(&sgr);
            styled = true;
        }
        rest = &rest[end..];
    }

    if styled {
        out.push_str(SGR_RESET);
    }

    out
}

/// Truncate `row` to `columns` visible columns, keeping escape sequences whole.
///
/// Escape sequences cost no columns and are copied verbatim, so a styled row is
/// truncated on visible text rather than inside a sequence, and a trailing
/// reset is preserved.
/// Truncation stops at the first character that does not fit; narrower
/// characters after it are also omitted.
/// A row that already fits is returned unchanged.
pub(super) fn truncate_row(row: &str, columns: usize) -> String {
    if display_width(row) <= columns {
        return row.to_owned();
    }

    let mut out = String::with_capacity(row.len());
    let mut budget = columns;
    let mut rest = row;

    while !rest.is_empty() {
        let text_end = rest.find('\x1b').unwrap_or(rest.len());
        if text_end == 0 {
            let end = escape_end(rest);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }

        let text = &rest[..text_end];
        let taken = push_bounded(&mut out, text, budget);
        budget = if taken < display_width(text) {
            0
        } else {
            budget - taken
        };
        rest = &rest[text_end..];
    }

    out
}

/// Append as much of `text` as fits in `budget` columns, returning the columns
/// it consumed.
fn push_bounded(out: &mut String, text: &str, budget: usize) -> usize {
    if budget == 0 {
        return 0;
    }

    let taken = &text[..prefix_end_for_width(text, budget)];
    out.push_str(taken);
    display_width(taken)
}

/// Byte offset just past the escape sequence at the start of `s`.
///
/// A CSI sequence ends at its final byte (`0x40`..
/// =`0x7e`) and an OSC string at BEL or ST; anything else is treated as a
/// two-byte escape.
/// A sequence that never terminates runs to the end of the row.
fn escape_end(s: &str) -> usize {
    let bytes = s.as_bytes();
    let Some(&introducer) = bytes.get(1) else {
        return s.len();
    };

    match introducer {
        b'[' => bytes
            .iter()
            .enumerate()
            .skip(2)
            .find(|(_, byte)| (0x40..=0x7e).contains(*byte))
            .map_or(s.len(), |(at, _)| at + 1),
        b']' => osc_end(s),
        // A malformed escape followed by non-ASCII: consume the escape byte
        // alone rather than slicing into a multi-byte character.
        _ if s.is_char_boundary(2) => 2,
        _ => 1,
    }
}

/// Byte offset just past the OSC string starting at `s`, or `s.len()` when it
/// never terminates.
fn osc_end(s: &str) -> usize {
    let bytes = s.as_bytes();

    for (at, &byte) in bytes.iter().enumerate().skip(2) {
        if byte == 0x07 {
            return at + 1;
        }
        if byte == 0x1b && bytes.get(at + 1) == Some(&b'\\') {
            return at + 2;
        }
    }

    s.len()
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
