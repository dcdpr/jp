//! Diff notes rendered beneath a suggestion preview.
//!
//! Both `jp review` and the browser render suggestions as removed and added
//! lines.
//! This module provides the shared line-ending notes shown beneath those lines
//! so both previews agree on trailing-newline and CRLF/LF changes.

/// Return diff notes (`\ ...`) describing line-ending differences between
/// `excerpt` and `replacement`.
///
/// Unified diff lines omit line-ending characters, so trailing-newline
/// additions or removals and CRLF/LF changes would otherwise be invisible.
/// Returns an empty `Vec` when line endings are unchanged.
#[must_use]
pub fn line_ending_notes(excerpt: &str, replacement: &str) -> Vec<String> {
    let mut notes = vec![];
    match (excerpt.ends_with('\n'), replacement.ends_with('\n')) {
        (false, true) => notes.push("\\ Adds a trailing line ending".to_owned()),
        (true, false) => notes.push("\\ Removes the trailing line ending".to_owned()),
        (true, true) | (false, false) => {}
    }
    if let (Some(from), Some(to)) = (line_ending_style(excerpt), line_ending_style(replacement))
        && from != to
    {
        notes.push(format!("\\ Changes line endings from {from} to {to}"));
    }

    notes
}

/// Return the line-ending style present in `text`, or `None` if `text` contains
/// no newlines.
fn line_ending_style(text: &str) -> Option<&'static str> {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;

    match (crlf > 0, lf > 0) {
        (true, true) => Some("mixed CRLF and LF"),
        (true, false) => Some("CRLF"),
        (false, true) => Some("LF"),
        (false, false) => None,
    }
}

#[cfg(test)]
#[path = "preview_tests.rs"]
mod tests;
