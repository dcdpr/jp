//! What the preview of a suggestion says beside its diff lines.
//!
//! `jp review` and the browser both render a suggestion as the lines it removes
//! and the lines it adds, and a reviewer applies a suggestion on what that
//! preview shows.
//! Both take the notes under those lines from here, so the two previews can't
//! disagree on what a suggestion does to line endings.

/// The changes `replacement` makes to the line endings of `excerpt`, the text
/// it replaces, each as a diff note (`\ ...`).
///
/// Diff lines show text without its line endings, so they read the same for a
/// replacement that adds or removes the line ending after its last line, or
/// turns CRLF line endings into LF ones.
/// Empty when the replacement makes no such change.
#[must_use]
pub fn line_ending_notes(excerpt: &str, replacement: &str) -> Vec<String> {
    let mut notes = vec![];
    match (excerpt.ends_with('\n'), replacement.ends_with('\n')) {
        (false, true) => notes.push("\\ Adds a line ending at the end".to_owned()),
        (true, false) => notes.push("\\ Removes the line ending at the end".to_owned()),
        (true, true) | (false, false) => {}
    }
    if let (Some(from), Some(to)) = (endings(excerpt), endings(replacement))
        && from != to
    {
        notes.push(format!("\\ Changes line endings from {from} to {to}"));
    }

    notes
}

/// The name of the line endings `text` holds; `None` when it holds none.
fn endings(text: &str) -> Option<&'static str> {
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
