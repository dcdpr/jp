//! Document reference mentions in prose: `RFD 042`, `RFD D12`, `T-005zd00`,
//! bare ticket IDs (`005zd00`), and `W-0a1b2c3`, each with an optional
//! `#section` fragment.
//!
//! [`mentions`] finds every candidate mention in raw source text.
//! `md-html` decides which candidates become links, linking only matches inside
//! plain text or spanning an entire code span.
//!
//! Matches the same reference syntax parsed by `references.mjs` and `jp wiki
//! check`.

use std::{ops::Range, sync::LazyLock};

use regex::Regex;

/// Optional `#section` heading fragment following a document reference.
const SECTION: &str = r"(?:#([\p{Alphabetic}\p{M}\p{Nd}\p{Pc}\p{Join_Control}-]+))?";

/// Regex matching RFD, wiki page, and ticket mentions in source text.
///
/// Capture groups: (1, 2) RFD ID and section; (3, 4) wiki page ID and section;
/// (5, 6, 7) optional ticket prefix, ticket ID, and section.
/// Uses ASCII word boundaries (`(?-u:\b)`) to match the site JavaScript regex.
static MENTION: LazyLock<Regex> = LazyLock::new(|| {
    let pattern = [
        format!(r"(?-u:\b)RFD\s+([0-9]{{3}}|D[0-9]{{2}})(?-u:\b){SECTION}"),
        format!(r"(?-u:\b)W-([0-9a-z]{{7}})(?-u:\b){SECTION}"),
        format!(r"(?-u:\b)(T-|T)?([0-9a-z]{{7}})(?-u:\b){SECTION}"),
    ]
    .join("|");

    // Pattern is constant and validated by unit tests.
    Regex::new(&pattern).expect("the mention pattern is valid")
});

/// A document mention matched in source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mention {
    /// Byte range of the full match, including any `#section` fragment.
    pub range: Range<usize>,

    /// Normalized document key: `042`, `D12`, `W-0a1b2c3`, or `T-005zd00`.
    pub key: String,

    /// Optional heading anchor without the leading `#`.
    pub section: Option<String>,
}

/// Find all document mentions in `source` in source order.
///
/// Because bare 7-character ticket IDs match ordinary words of lowercase
/// letters and digits, many returned `T-` candidates will not correspond to an
/// actual ticket until resolved against the known document map.
pub(crate) fn mentions(source: &str) -> Vec<Mention> {
    MENTION
        .captures_iter(source)
        .filter_map(|captures| {
            let (key, section) = if let Some(id) = captures.get(1) {
                (id.as_str().to_owned(), captures.get(2))
            } else if let Some(id) = captures.get(3) {
                (format!("W-{}", id.as_str()), captures.get(4))
            } else {
                (format!("T-{}", captures.get(6)?.as_str()), captures.get(7))
            };

            Some(Mention {
                range: captures.get(0)?.range(),
                key,
                section: section.map(|section| section.as_str().to_owned()),
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "mentions_tests.rs"]
mod tests;
