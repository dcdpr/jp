use super::*;

/// The text an event sequence renders to, ignoring everything that carries
/// none.
fn text(events: &[Event]) -> String {
    events
        .iter()
        .filter_map(|e| e.as_part().and_then(EventPart::as_text))
        .collect()
}

/// Drive a chain through one stream, a `MaxTokens` cut, and a continuation.
fn chain_two_streams(min_overlap: usize, first: &str, second: &str) -> Vec<Event> {
    let mut chain = EventChain::new().with_min_overlap(min_overlap);
    let mut out = vec![];

    out.extend(chain.ingest(Event::message(0, first)));
    out.extend(chain.ingest(Event::Finished(FinishReason::MaxTokens)));
    out.extend(chain.ingest(Event::message(0, second)));
    out.extend(chain.ingest(Event::Finished(FinishReason::Completed)));

    out
}

/// A continuation that ends before it has produced `min_overlap` characters
/// still has to be merged: no more text is coming, so emitting both sides
/// verbatim repeats whatever they share.
///
/// Three characters is the floor the giving-up path settles for.
#[test]
fn a_short_continuation_is_merged_on_its_overlap() {
    let events = chain_two_streams(10, "abcdefXYZ", "XYZ!");
    assert_eq!(text(&events), "abcdefXYZ!");
}

/// The same inputs with a continuation long enough to clear `min_overlap` on
/// its own, so the case above cannot pass merely because merging works at all.
#[test]
fn a_long_continuation_is_merged_on_its_overlap() {
    let events = chain_two_streams(3, "abcdefXYZ", "XYZ! and more text");
    assert_eq!(text(&events), "abcdefXYZ! and more text");
}

/// Two streams sharing nothing are concatenated, which is what makes the merges
/// above a claim about the overlap rather than about dropping text.
#[test]
fn a_continuation_with_no_overlap_is_appended() {
    let events = chain_two_streams(3, "abcdef", "wxyz");
    assert_eq!(text(&events), "abcdefwxyz");
}
