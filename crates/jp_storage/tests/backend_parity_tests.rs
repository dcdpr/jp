//! Parity tests: verify that `FsStorageBackend` and `InMemoryStorageBackend`
//! exhibit the same observable behavior across all four backend traits.
//!
//! Each test is run against both backends via the `with_backends!` helper.
#![expect(
    clippy::tests_outside_test_module,
    reason = "integration tests need no cfg(test) module: rust-lang/rust-clippy#11024"
)]

use std::sync::Arc;

use camino_tempfile::tempdir;
use chrono::{TimeZone as _, Utc};
use jp_config::PartialAppConfig;
use jp_conversation::{Conversation, ConversationId, ConversationStream, event::ChatRequest};
use jp_storage::backend::{
    ConversationFilter, FsStorageBackend, InMemoryStorageBackend, LoadBackend, LockBackend,
    NullLockBackend, PersistBackend, Projection, SessionBackend,
};

fn test_id(secs: i64) -> ConversationId {
    ConversationId::try_from(Utc.timestamp_opt(secs, 0).unwrap()).unwrap()
}

/// Run a test body against both an `FsStorageBackend` and an
/// `InMemoryStorageBackend`.
macro_rules! with_backends {
    ($name:ident, |$b:ident| $body:block) => {
        mod $name {
            use super::*;

            #[test]
            fn fs() {
                let dir = tempdir().unwrap();
                let $b: Arc<dyn BackendBundle> = Arc::new(
                    FsStorageBackend::new(dir.path())
                        .unwrap()
                        .with_user_storage(dir.path(), None, "parity")
                        .unwrap(),
                );
                $body
            }

            #[test]
            fn memory() {
                let $b: Arc<dyn BackendBundle> = Arc::new(InMemoryStorageBackend::new());
                $body
            }
        }
    };
}

/// Trait alias so tests can use a single backend object for all four traits.
trait BackendBundle: PersistBackend + LoadBackend + LockBackend + SessionBackend {}
impl<T: PersistBackend + LoadBackend + LockBackend + SessionBackend> BackendBundle for T {}

with_backends!(write_then_load_metadata, |b| {
    let id = test_id(1_000_000);
    let meta = Conversation {
        title: Some("hello".into()),
        ..Default::default()
    };
    let events = ConversationStream::new_test();

    b.write(&id, &meta, &events, Projection::Projected).unwrap();

    let loaded = b.load_conversation_metadata(&id).unwrap();
    assert_eq!(loaded.title.as_deref(), Some("hello"));
});

with_backends!(write_then_load_stream, |b| {
    let id = test_id(1_000_000);
    let meta = Conversation::default();
    let events = ConversationStream::new_test();

    b.write(&id, &meta, &events, Projection::Projected).unwrap();

    let loaded = b
        .load_conversation_stream(&id, &PartialAppConfig::empty())
        .unwrap();
    assert!(loaded.is_empty());
});

with_backends!(write_then_load_events, |b| {
    let id = test_id(1_000_000);
    let mut events = ConversationStream::new_test();
    events.start_turn(ChatRequest::from("hello"));

    b.write(
        &id,
        &Conversation::default(),
        &events,
        Projection::Projected,
    )
    .unwrap();

    let loaded = b.load_conversation_events(&id).unwrap();
    assert_eq!(loaded.len(), 2, "TurnStart and ChatRequest");
    assert_eq!(
        loaded[1].as_chat_request().map(|req| req.content.as_str()),
        Some("hello")
    );
});

with_backends!(load_missing_events_errors, |b| {
    let id = test_id(1_000_000);
    assert!(b.load_conversation_events(&id).is_err());
});

with_backends!(remove_then_load_fails, |b| {
    let id = test_id(1_000_000);
    b.write(
        &id,
        &Conversation::default(),
        &ConversationStream::new_test(),
        Projection::Projected,
    )
    .unwrap();

    b.remove(&id).unwrap();

    assert!(b.load_conversation_metadata(&id).is_err());
    assert!(
        b.load_conversation_stream(&id, &PartialAppConfig::empty())
            .is_err()
    );
});

with_backends!(remove_nonexistent_is_ok, |b| {
    let id = test_id(1_000_000);
    b.remove(&id).unwrap();
});

with_backends!(load_missing_metadata_errors, |b| {
    let id = test_id(1_000_000);
    assert!(b.load_conversation_metadata(&id).is_err());
});

with_backends!(load_missing_stream_errors, |b| {
    let id = test_id(1_000_000);
    assert!(
        b.load_conversation_stream(&id, &PartialAppConfig::empty())
            .is_err()
    );
});

with_backends!(load_ids_empty, |b| {
    assert_eq!(b.load_conversation_ids(ConversationFilter::default()), []
        as [ConversationId; 0]);
});

with_backends!(load_ids_returns_written, |b| {
    let id1 = test_id(1_000_000);
    let id2 = test_id(2_000_000);

    b.write(
        &id2,
        &Conversation::default(),
        &ConversationStream::new_test(),
        Projection::Projected,
    )
    .unwrap();
    b.write(
        &id1,
        &Conversation::default(),
        &ConversationStream::new_test(),
        Projection::Projected,
    )
    .unwrap();

    let ids = b.load_conversation_ids(ConversationFilter::default());
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&id1));
    assert!(ids.contains(&id2));
});

with_backends!(archive_and_unarchive, |b| {
    let id = test_id(1_000_000);
    b.write(
        &id,
        &Conversation::default(),
        &ConversationStream::new_test(),
        Projection::Projected,
    )
    .unwrap();

    // After archiving, ID disappears from active, appears in archived.
    b.archive(&id).unwrap();
    assert_eq!(b.load_conversation_ids(ConversationFilter::default()), []
        as [ConversationId; 0]);
    assert_eq!(
        b.load_conversation_ids(ConversationFilter { archived: true }),
        vec![id]
    );

    // Metadata is still loadable.
    assert!(b.load_conversation_metadata(&id).is_ok());

    // Unarchive restores it.
    b.unarchive(&id).unwrap();
    assert_eq!(
        b.load_conversation_ids(ConversationFilter::default()),
        vec![id]
    );
    assert_eq!(
        b.load_conversation_ids(ConversationFilter { archived: true }),
        [] as [ConversationId; 0]
    );
});

with_backends!(archive_nonexistent_is_not_found, |b| {
    let id = test_id(1_000_000);
    let result = b.archive(&id);
    assert!(
        result.is_err(),
        "archiving a nonexistent conversation should fail"
    );
});

with_backends!(unarchive_nonexistent_is_not_found, |b| {
    let id = test_id(1_000_000);
    let result = b.unarchive(&id);
    assert!(
        result.is_err(),
        "unarchiving a nonexistent conversation should fail"
    );
});

with_backends!(load_archived_ids_empty_when_no_archive_dir, |b| {
    assert_eq!(
        b.load_conversation_ids(ConversationFilter { archived: true }),
        [] as [ConversationId; 0]
    );
});

with_backends!(archived_metadata_loadable_after_archive, |b| {
    let id = test_id(1_000_000);
    b.write(
        &id,
        &Conversation::default(),
        &ConversationStream::new_test(),
        Projection::Projected,
    )
    .unwrap();

    b.archive(&id).unwrap();

    // Metadata should be loadable from the archive partition.
    let meta = b.load_conversation_metadata(&id).unwrap();
    assert_eq!(meta.title, None);
});

with_backends!(load_expired_none_when_no_expiry, |b| {
    let id = test_id(1_000_000);
    b.write(
        &id,
        &Conversation::default(),
        &ConversationStream::new_test(),
        Projection::Projected,
    )
    .unwrap();

    let expired = b.load_expired_conversation_ids(Utc::now());
    assert_eq!(expired, [] as [ConversationId; 0]);
});

with_backends!(load_expired_returns_past, |b| {
    let id = test_id(1_000_000);
    let past = Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();
    let meta = Conversation::default().with_ephemeral(Some(past));

    b.write(
        &id,
        &meta,
        &ConversationStream::new_test(),
        Projection::Projected,
    )
    .unwrap();

    let expired = b.load_expired_conversation_ids(Utc::now());
    assert_eq!(expired.len(), 1);
    assert_eq!(expired[0], id);
});

with_backends!(load_expired_skips_future, |b| {
    let id = test_id(1_000_000);
    let future = Utc::now() + chrono::Duration::hours(1);
    let meta = Conversation::default().with_ephemeral(Some(future));

    b.write(
        &id,
        &meta,
        &ConversationStream::new_test(),
        Projection::Projected,
    )
    .unwrap();

    let expired = b.load_expired_conversation_ids(Utc::now());
    assert_eq!(expired, [] as [ConversationId; 0]);
});

with_backends!(lock_acquire_and_release, |b| {
    let guard = b.try_lock("conv-1", None).unwrap();
    assert!(guard.is_some(), "first lock should succeed");

    // Second attempt on the same conversation.
    let second = b.try_lock("conv-1", None).unwrap();
    // Both backends should deny the second lock while the first is held.
    // (FsStorageBackend uses flock, InMemoryStorageBackend uses a HashSet.)
    assert!(second.is_none(), "second lock should fail");

    drop(guard);

    let third = b.try_lock("conv-1", None).unwrap();
    assert!(third.is_some(), "lock after release should succeed");
});

with_backends!(lock_different_conversations_independent, |b| {
    let _g1 = b.try_lock("conv-1", None).unwrap();
    let g2 = b.try_lock("conv-2", None).unwrap();
    assert!(g2.is_some(), "different conversations should not conflict");
});

with_backends!(session_roundtrip, |b| {
    let data = serde_json::json!({ "conv": "abc" });
    b.save_session("sess-1", &data).unwrap();

    let loaded = b.load_session("sess-1").unwrap().unwrap();
    assert_eq!(loaded, data);
});

with_backends!(session_load_missing_returns_none, |b| {
    let loaded = b.load_session("nonexistent").unwrap();
    assert!(loaded.is_none());
});

with_backends!(session_overwrite, |b| {
    b.save_session("key", &serde_json::json!("first")).unwrap();
    b.save_session("key", &serde_json::json!("second")).unwrap();

    let loaded = b.load_session("key").unwrap().unwrap();
    assert_eq!(loaded, serde_json::json!("second"));
});

with_backends!(session_list_keys, |b| {
    b.save_session("alpha", &serde_json::json!("a")).unwrap();
    b.save_session("beta", &serde_json::json!("b")).unwrap();

    let mut keys = b.list_session_keys();
    keys.sort();
    assert_eq!(keys, vec!["alpha", "beta"]);
});

#[test]
fn null_lock_always_succeeds() {
    let backend = NullLockBackend;

    let g1 = backend.try_lock("conv-1", None).unwrap();
    assert!(g1.is_some());

    // A second lock on the same conversation also succeeds (no exclusion).
    let g2 = backend.try_lock("conv-1", None).unwrap();
    assert!(g2.is_some());
}

#[test]
fn null_lock_info_returns_none() {
    let backend = NullLockBackend;
    assert!(backend.lock_info("conv-1").is_none());
}

#[test]
fn null_lock_no_orphans() {
    let backend = NullLockBackend;
    assert_eq!(backend.list_orphaned_locks(), [] as [ConversationId; 0]);
}
