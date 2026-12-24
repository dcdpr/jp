//! Applying suggestions to a file's text: the splicing `review_apply` does,
//! apart from reading and writing files.
//!
//! Edits are byte ranges of one text, each replaced by its suggestion's text.
//! They are applied in order of where they start; an edit that overlaps one
//! applied before it is skipped, and the others still apply.

use std::ops;

/// One suggestion to apply: the comment it is on, the bytes of the text it
/// replaces, and what it replaces them with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Edit {
    pub number: u32,
    pub bytes: ops::Range<usize>,
    pub replacement: String,
}

/// A text with suggestions applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Spliced {
    pub text: String,

    /// Each edit applied, by comment number, with the bytes its replacement
    /// takes in `text`.
    pub applied: Vec<(u32, ops::Range<usize>)>,

    /// Each edit skipped, by comment number, with the number of the applied
    /// edit it overlaps.
    pub overlapping: Vec<(u32, u32)>,
}

/// `text` with `edits` applied in order of where they start.
///
/// An edit that starts inside one applied before it is skipped; an insertion
/// right where another edit ends is not.
/// Every edit's bytes lie inside `text`, on character boundaries.
pub(crate) fn splice(text: &str, mut edits: Vec<Edit>) -> Spliced {
    edits.sort_by_key(|edit| (edit.bytes.start, edit.bytes.end, edit.number));

    let mut out = String::with_capacity(text.len());
    let mut applied = vec![];
    let mut overlapping = vec![];
    // Where the text not yet copied starts, and the edit that ends there.
    let mut copied = 0;
    let mut last: Option<u32> = None;
    for edit in edits {
        if let Some(last) = last
            && edit.bytes.start < copied
        {
            overlapping.push((edit.number, last));
            continue;
        }

        out.push_str(&text[copied..edit.bytes.start]);
        let start = out.len();
        out.push_str(&edit.replacement);
        applied.push((edit.number, start..out.len()));
        copied = edit.bytes.end;
        last = Some(edit.number);
    }
    out.push_str(&text[copied..]);

    Spliced {
        text: out,
        applied,
        overlapping,
    }
}

#[cfg(test)]
#[path = "apply_tests.rs"]
mod tests;
