use chrono::{TimeZone as _, Utc};
use jp_conversation::{
    ConversationStream,
    event::{ChatRequest, ConversationEvent, TurnStart},
    thread::ThreadBuilder,
};

use super::test_support::{
    SHARED_TEST_MODEL, assert_rewrite_preserves_meaning, catalog_model_details,
};
use crate::query::ChatQuery;

#[test]
fn plain_request_has_semantic_parity() {
    let timestamp = Utc.with_ymd_and_hms(2026, 9, 9, 12, 0, 0).unwrap();
    let mut events = ConversationStream::new_test().with_created_at(timestamp);
    events.extend([
        ConversationEvent::new(TurnStart::default(), timestamp),
        ConversationEvent::new(ChatRequest::from("hello"), timestamp),
    ]);
    let query = ChatQuery::from(
        ThreadBuilder::new()
            .with_system_prompt("You are JP.")
            .with_events(events)
            .build()
            .unwrap(),
    );

    assert_rewrite_preserves_meaning(&catalog_model_details(SHARED_TEST_MODEL), query);
}
