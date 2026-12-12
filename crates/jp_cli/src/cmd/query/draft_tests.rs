use std::{fs, time::Duration};

use camino::Utf8PathBuf;
use camino_tempfile::Utf8TempDir;
use chrono::{DateTime, Utc};

use super::*;

fn draft_fixture() -> (FsStorageBackend, ConversationId, Utf8PathBuf, Utf8TempDir) {
    let tmp = camino_tempfile::tempdir().unwrap();
    let fs = FsStorageBackend::new(&tmp.path().join(".jp"))
        .unwrap()
        .with_user_storage(&tmp.path().join("user"), None, "abc")
        .unwrap();

    let id =
        ConversationId::try_from(DateTime::<Utc>::UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .unwrap();
    let dir = fs.build_conversation_dir(&id, None, true);
    fs::create_dir_all(&dir).unwrap();

    let path = dir.join(editor::QUERY_FILENAME);
    fs::write(&path, "the request this turn sent").unwrap();

    (fs, id, path, tmp)
}

#[test]
fn cleanup_keeps_a_draft_written_after_the_request() {
    let (fs, id, path, _tmp) = draft_fixture();
    let at_send = draft_fingerprint(Some(&fs), &id);

    fs::write(&path, "the follow-up typed during the turn").unwrap();

    cleanup_query_message_file(
        Some(&fs),
        &id,
        DraftRemoval::IfUnchanged(at_send.as_deref()),
    );

    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "the follow-up typed during the turn"
    );
}

#[test]
fn cleanup_removes_the_draft_the_turn_sent() {
    let (fs, id, path, _tmp) = draft_fixture();
    let at_send = draft_fingerprint(Some(&fs), &id);

    cleanup_query_message_file(
        Some(&fs),
        &id,
        DraftRemoval::IfUnchanged(at_send.as_deref()),
    );

    assert!(!path.exists(), "the request that was sent is cleaned up");
}

#[test]
fn reply_draft_replaces_the_stored_draft() {
    let (fs, id, path, _tmp) = draft_fixture();
    let at_send = draft_fingerprint(Some(&fs), &id);
    let draft = ReplyDraft::new(Some(Arc::new(fs)), id, at_send);

    let saved = draft.save("a reply typed but not sent").unwrap();

    assert_eq!(saved, DraftSave::Saved);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "a reply typed but not sent"
    );
}

#[test]
fn reply_draft_keeps_a_draft_written_during_the_turn() {
    // Another client, such as a plugin's `write_draft`, saved a draft after the
    // request was sent. The reply must not replace text nobody here has seen.
    let (fs, id, path, _tmp) = draft_fixture();
    let at_send = draft_fingerprint(Some(&fs), &id);
    fs::write(&path, "a follow-up drafted in another client").unwrap();

    let saved = ReplyDraft::new(Some(Arc::new(fs)), id, at_send)
        .save("a reply typed but not sent")
        .unwrap();

    assert_eq!(saved, DraftSave::Changed);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "a follow-up drafted in another client"
    );
}

#[test]
fn reply_draft_keeps_a_draft_that_appeared_during_the_turn() {
    let (fs, id, path, _tmp) = draft_fixture();
    fs::remove_file(&path).unwrap();
    let at_send = draft_fingerprint(Some(&fs), &id);
    fs::write(&path, "a follow-up drafted in another client").unwrap();

    let saved = ReplyDraft::new(Some(Arc::new(fs)), id, at_send)
        .save("a reply typed but not sent")
        .unwrap();

    assert_eq!(saved, DraftSave::Changed);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "a follow-up drafted in another client"
    );
}

#[test]
fn reply_draft_replaces_a_reply_it_saved_itself() {
    // A second `Esc` in the same turn replaces the first reply, through any
    // clone of the draft.
    let (fs, id, path, _tmp) = draft_fixture();
    let at_send = draft_fingerprint(Some(&fs), &id);
    let draft = ReplyDraft::new(Some(Arc::new(fs)), id, at_send);

    let first = draft.save("a first reply").unwrap();
    let second = draft.clone().save("a second reply").unwrap();

    assert_eq!((first, second), (DraftSave::Saved, DraftSave::Saved));
    assert_eq!(fs::read_to_string(&path).unwrap(), "a second reply");
}

#[test]
fn reply_draft_survives_the_cleanup_of_the_request_it_replaced() {
    // The turn fingerprints the draft when it sends its request, and removes
    // the draft afterwards only if it still holds that request.
    let (fs, id, path, _tmp) = draft_fixture();
    let fs = Arc::new(fs);
    let at_send = draft_fingerprint(Some(&fs), &id);

    ReplyDraft::new(Some(Arc::clone(&fs)), id, at_send.clone())
        .save("a reply typed but not sent")
        .unwrap();
    cleanup_query_message_file(
        Some(&fs),
        &id,
        DraftRemoval::IfUnchanged(at_send.as_deref()),
    );

    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "a reply typed but not sent"
    );
}

#[test]
fn reply_draft_without_a_store_saves_nothing() {
    let (_fs, id, path, _tmp) = draft_fixture();

    assert_eq!(
        ReplyDraft::none().save("a reply").unwrap(),
        DraftSave::Unavailable
    );
    assert_eq!(
        ReplyDraft::new(None, id, None).save("a reply").unwrap(),
        DraftSave::Unavailable
    );

    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "the request this turn sent"
    );
}

#[test]
fn reply_draft_without_user_local_storage_saves_nothing() {
    // With no user-local store the conversation's only directory is in the
    // workspace's own storage, where a draft could end up committed.
    let tmp = camino_tempfile::tempdir().unwrap();
    let fs = FsStorageBackend::new(&tmp.path().join(".jp")).unwrap();
    let id =
        ConversationId::try_from(DateTime::<Utc>::UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .unwrap();
    let dir = fs.build_conversation_dir(&id, None, false);
    fs::create_dir_all(&dir).unwrap();

    let saved = ReplyDraft::new(Some(Arc::new(fs)), id, None)
        .save("a reply")
        .unwrap();

    assert_eq!(saved, DraftSave::Unavailable);
    assert!(!dir.join(editor::QUERY_FILENAME).exists());
}

#[test]
fn cleanup_any_removes_a_replaced_draft() {
    let (fs, id, path, _tmp) = draft_fixture();

    fs::write(&path, "something else entirely").unwrap();

    cleanup_query_message_file(Some(&fs), &id, DraftRemoval::Any);

    assert!(!path.exists());
}
