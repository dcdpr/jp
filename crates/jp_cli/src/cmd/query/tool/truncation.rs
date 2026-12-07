//! Bounding the tool responses a turn records and sends to the assistant.
//!
//! [`cap`] truncates one response to a [`Limit`] and reports what it removed,
//! so the caller can tell the user.
//! [`limit`] picks the limit for a call: the smaller of the tool's
//! `size_threshold` and the most the provider delivers to the model intact.

use std::fmt;

use jp_config::{conversation::tool::size_threshold::SizeThreshold, types::byte_size::ByteSize};

use super::executor::Review;

/// What set the limit a response is truncated to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LimitSource {
    /// The tool's `size_threshold`.
    SizeThreshold,

    /// The most the provider delivers to the model intact.
    Provider,
}

impl fmt::Display for LimitSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SizeThreshold => "size_threshold",
            Self::Provider => "provider limit",
        })
    }
}

/// The largest response, in bytes, and what set that size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limit {
    pub bytes: ByteSize,
    pub source: LimitSource,
}

/// The limit for one response: the smaller of `threshold` and `ceiling`.
///
/// On a tie the threshold is named, since it is the one the user can change.
/// Returns `None` when neither limits the response.
pub(crate) fn limit(threshold: Option<SizeThreshold>, ceiling: Option<ByteSize>) -> Option<Limit> {
    let threshold = threshold.and_then(SizeThreshold::bytes).map(|bytes| Limit {
        bytes,
        source: LimitSource::SizeThreshold,
    });
    let ceiling = ceiling.map(|bytes| Limit {
        bytes,
        source: LimitSource::Provider,
    });

    match (threshold, ceiling) {
        (Some(threshold), Some(ceiling)) if ceiling.bytes < threshold.bytes => Some(ceiling),
        (threshold, ceiling) => threshold.or(ceiling),
    }
}

/// A response that was truncated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Truncation {
    /// The response's size before truncation.
    pub original: ByteSize,

    /// The response's size after truncation, marker included.
    pub sent: ByteSize,

    pub limit: Limit,
}

impl Truncation {
    /// The line telling the user the assistant received less of `tool_name`'s
    /// response than the terminal showed.
    pub(crate) fn notice(&self, tool_name: &str) -> String {
        format!(
            "{tool_name}: sent {} of {} to the assistant ({})",
            self.sent.human(),
            self.original.human(),
            self.limit.source
        )
    }
}

/// Truncate `review`'s response text to at most `limit` bytes, marker included.
///
/// The text is truncated at a UTF-8 character boundary and ends in a marker
/// stating its original size, such as `... [truncated, 623.0 KB → 256.0 KB]`.
/// The review is then marked as replaced, so the execution service delivers the
/// truncated text to the tool call's caller rather than the original result.
///
/// Returns `None`, and leaves the review untouched, when the text fits.
pub(crate) fn cap(review: &mut Review, limit: Limit) -> Option<Truncation> {
    let max = usize::try_from(limit.bytes.as_bytes()).unwrap_or(usize::MAX);
    let text = match &mut review.response.result {
        Ok(text) | Err(text) => text,
    };
    if text.len() <= max {
        return None;
    }

    let original = byte_size(text.len());
    let marker = format!(
        "\n... [truncated, {} → {}]",
        original.human(),
        limit.bytes.human()
    );
    let keep = text.floor_char_boundary(max.saturating_sub(marker.len()));
    text.truncate(keep);
    text.push_str(&marker);
    review.edited = true;

    Some(Truncation {
        original,
        sent: byte_size(text.len()),
        limit,
    })
}

fn byte_size(bytes: usize) -> ByteSize {
    ByteSize::from_bytes(u64::try_from(bytes).unwrap_or(u64::MAX))
}

#[cfg(test)]
#[path = "truncation_tests.rs"]
mod tests;
