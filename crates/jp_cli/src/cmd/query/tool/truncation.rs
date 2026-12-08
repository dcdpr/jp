//! Truncating tool responses before persistence and delivery to the assistant.
//!
//! [`limit`] resolves the effective byte [`Limit`] for a tool call from the
//! tool's `size_threshold` and the provider's response ceiling.
//! [`cap`] truncates a [`Review`]'s response text to that limit and returns
//! [`Truncation`] metadata when truncation occurred.

use std::fmt;

use jp_config::{conversation::tool::size_threshold::SizeThreshold, types::byte_size::ByteSize};

use super::executor::Review;

/// Which constraint determined the truncation limit for a tool response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LimitSource {
    /// The tool's configured `size_threshold`.
    SizeThreshold,

    /// The active provider's per-response ceiling.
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

/// Effective byte limit for a tool response and the constraint that set it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limit {
    pub bytes: ByteSize,
    pub source: LimitSource,
}

/// Resolve the effective byte limit for a tool response as the smaller of
/// `threshold` and `ceiling`.
///
/// Prefers [`LimitSource::SizeThreshold`] on a tie because the user can
/// configure it.
/// Returns `None` when neither constraint applies.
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

/// Metadata describing a truncated tool response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Truncation {
    /// Response size before truncation.
    pub original: ByteSize,

    /// Response size after truncation, including the truncation marker.
    pub sent: ByteSize,

    pub limit: Limit,
}

impl Truncation {
    /// Format the stderr notice reporting that `tool_name`'s response was
    /// truncated.
    pub(crate) fn notice(&self, tool_name: &str) -> String {
        format!(
            "{tool_name}: sent {} of {} to the assistant ({})",
            self.sent.human(),
            self.original.human(),
            self.limit.source
        )
    }
}

/// Truncate `review`'s response text to at most `limit` bytes, including the
/// truncation marker.
///
/// Truncates at a UTF-8 character boundary, appends a marker such as `...
/// [truncated, 623.0 KB → 256.0 KB]`, and sets `review.edited = true` so the
/// execution service delivers the truncated text to the caller.
///
/// Returns `None` without modifying `review` when the response fits within
/// `limit`.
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
