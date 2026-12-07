use jp_conversation::event::ToolCallResponse;

use super::*;

const KB: u64 = 1024;
const MB: u64 = 1024 * KB;

fn review(result: Result<String, String>) -> Review {
    Review::unchanged(ToolCallResponse {
        id: "call-1".into(),
        result,
    })
}

fn threshold(bytes: u64) -> Limit {
    Limit {
        bytes: ByteSize::from_bytes(bytes),
        source: LimitSource::SizeThreshold,
    }
}

#[test]
fn a_response_within_the_limit_is_left_alone() {
    let mut review = review(Ok("a".repeat(1024)));

    assert_eq!(cap(&mut review, threshold(KB)), None);
    assert_eq!(review.response.result, Ok("a".repeat(1024)));
    assert!(!review.edited);
}

#[test]
fn an_oversized_response_ends_in_a_marker_within_the_limit() {
    let mut review = review(Ok("a".repeat(5000)));

    let truncation = cap(&mut review, threshold(KB)).unwrap();

    let marker = "\n... [truncated, 4.8 KB → 1.0 KB]";
    let expected = format!("{}{marker}", "a".repeat(1024 - marker.len()));
    assert_eq!(review.response.result, Ok(expected));
    assert_eq!(truncation, Truncation {
        original: ByteSize::from_bytes(5000),
        sent: ByteSize::from_bytes(1024),
        limit: threshold(KB),
    });
}

// The execution service delivers a review's recorded text only when the review
// says it was replaced; otherwise the caller would get the full original.
#[test]
fn a_truncated_response_is_marked_as_replaced() {
    let mut review = review(Ok("a".repeat(5000)));

    cap(&mut review, threshold(KB)).unwrap();

    assert!(review.edited);
}

#[test]
fn an_error_response_is_truncated_the_same_way() {
    let mut review = review(Err("e".repeat(5000)));

    cap(&mut review, threshold(KB)).unwrap();

    let marker = "\n... [truncated, 4.8 KB → 1.0 KB]";
    assert_eq!(
        review.response.result,
        Err(format!("{}{marker}", "e".repeat(1024 - marker.len())))
    );
}

// Truncating at the byte limit would split a multi-byte character and leave
// invalid UTF-8; the cut moves back to the start of that character instead.
#[test]
fn truncation_never_splits_a_character() {
    let mut review = review(Ok("é".repeat(3000)));

    let truncation = cap(&mut review, threshold(KB)).unwrap();

    let marker = "\n... [truncated, 5.8 KB → 1.0 KB]";
    // 1024 bytes less the marker is an odd count, which falls mid-character,
    // so one fewer byte is kept.
    let kept = (1024 - marker.len()) / 2;
    assert_eq!(
        review.response.result,
        Ok(format!("{}{marker}", "é".repeat(kept)))
    );
    assert_eq!(
        truncation.sent,
        ByteSize::from_bytes(u64::try_from(kept * 2 + marker.len()).unwrap())
    );
}

#[test]
fn the_notice_names_the_tool_the_sizes_and_the_limit() {
    let truncation = Truncation {
        original: ByteSize::from_bytes(3_250_586),
        sent: ByteSize::from_bytes(262_144),
        limit: threshold(256 * KB),
    };

    assert_eq!(
        truncation.notice("fs_list_files"),
        "fs_list_files: sent 256.0 KB of 3.1 MB to the assistant (size_threshold)"
    );
}

#[test]
fn the_notice_names_a_provider_limit() {
    let truncation = Truncation {
        original: ByteSize::from_bytes(2 * 1024 * KB),
        sent: ByteSize::from_bytes(500_000),
        limit: Limit {
            bytes: ByteSize::from_bytes(500_000),
            source: LimitSource::Provider,
        },
    };

    assert_eq!(
        truncation.notice("cargo_expand"),
        "cargo_expand: sent 488.2 KB of 2.0 MB to the assistant (provider limit)"
    );
}

#[test]
fn the_limit_is_the_smaller_of_the_threshold_and_the_ceiling() {
    let ceiling = Some(ByteSize::from_bytes(500_000));

    assert_eq!(
        limit(Some(SizeThreshold::DEFAULT), ceiling),
        Some(threshold(256 * KB))
    );
    assert_eq!(
        limit(
            Some(SizeThreshold::Bytes(ByteSize::from_bytes(MB))),
            ceiling
        ),
        Some(Limit {
            bytes: ByteSize::from_bytes(500_000),
            source: LimitSource::Provider,
        })
    );
}

// `unlimited` lifts JP's own limit, not the provider's: raising the threshold
// past what the provider accepts must not bring back a result it would refuse.
#[test]
fn an_unlimited_threshold_still_meets_the_providers_ceiling() {
    assert_eq!(
        limit(
            Some(SizeThreshold::Unlimited),
            Some(ByteSize::from_bytes(500_000))
        ),
        Some(Limit {
            bytes: ByteSize::from_bytes(500_000),
            source: LimitSource::Provider,
        })
    );
    assert_eq!(limit(Some(SizeThreshold::Unlimited), None), None);
}

#[test]
fn a_response_with_no_tool_config_meets_only_the_ceiling() {
    assert_eq!(limit(None, None), None);
    assert_eq!(
        limit(None, Some(ByteSize::from_bytes(500_000))),
        Some(Limit {
            bytes: ByteSize::from_bytes(500_000),
            source: LimitSource::Provider,
        })
    );
}

#[test]
fn a_tie_names_the_threshold() {
    assert_eq!(
        limit(
            Some(SizeThreshold::Bytes(ByteSize::from_bytes(500_000))),
            Some(ByteSize::from_bytes(500_000))
        ),
        Some(threshold(500_000))
    );
}
