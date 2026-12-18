use super::EventChain;
use crate::event::{Event, FinishReason};

/// A response merged from a continuation stream is one response, so the
/// continuation's `ResponseStart` is dropped.
///
/// Forwarding it would place the marker ahead of the first stream's buffered
/// tail, and reset any per-response limit in the middle of the response.
#[test]
fn a_merged_continuation_starts_one_response() {
    let mut chain = EventChain::new().with_min_overlap(5);

    let events: Vec<_> = [
        Event::ResponseStart,
        Event::message(0, "The quick brown fox jumps"),
        Event::flush(0),
        Event::Finished(FinishReason::MaxTokens),
        Event::ResponseStart,
        Event::message(0, "fox jumps over the lazy dog"),
        Event::flush(0),
        Event::Finished(FinishReason::Completed),
    ]
    .into_iter()
    .flat_map(|event| chain.ingest(event))
    .collect();

    assert_eq!(events, vec![
        Event::ResponseStart,
        Event::message(0, "The quick brown fox jumps"),
        Event::flush(0),
        Event::message(0, " over the lazy dog"),
        Event::flush(0),
        Event::Finished(FinishReason::Completed),
    ]);
}
