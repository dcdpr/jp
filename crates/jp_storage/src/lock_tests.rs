use std::fs;

use camino_tempfile::tempdir;

use super::*;
use crate::Storage;

#[cfg(unix)]
#[test]
fn conversation_release_preserves_open_lock_handles() {
    let tmp = tempdir().unwrap();
    let storage = Storage::new(tmp.path().join("workspace"))
        .unwrap()
        .with_user_storage(&tmp.path().join("user"), None, "abc")
        .unwrap();
    let guard = storage
        .try_lock_conversation("conv-1", None)
        .unwrap()
        .unwrap();
    let path = storage.lock_file_path("conv-1").unwrap();

    // A contender can open the inode before the holder releases it, then be
    // descheduled before attempting flock. No timing is needed to force this.
    let contender = File::open(&path).unwrap();
    assert!(!try_exclusive_lock(&contender));
    drop(guard);
    assert!(try_exclusive_lock(&contender));

    assert!(
        storage
            .try_lock_conversation("conv-1", None)
            .unwrap()
            .is_none()
    );
    assert!(storage.is_conversation_locked("conv-1"));
    drop(contender);
    assert!(!storage.is_conversation_locked("conv-1"));
    assert!(
        storage
            .try_lock_conversation("conv-1", None)
            .unwrap()
            .is_some()
    );
}

#[test]
fn unlocked_conversation_files_do_not_report_a_holder() {
    let tmp = tempdir().unwrap();
    let storage = Storage::new(tmp.path()).unwrap();
    let path = tmp.path().join("locks/conv-1.lock");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        r#"{"pid":42,"session":"finished","acquired_at":"2025-07-19T14:00:00Z"}"#,
    )
    .unwrap();

    assert!(!storage.is_conversation_locked("conv-1"));
    assert!(storage.read_conversation_lock_info("conv-1").is_none());

    let guard = storage
        .try_lock_conversation("conv-1", Some("active"))
        .unwrap()
        .unwrap();
    assert_eq!(
        storage
            .read_conversation_lock_info("conv-1")
            .unwrap()
            .session
            .as_deref(),
        Some("active")
    );
    drop(guard);
    assert!(storage.read_conversation_lock_info("conv-1").is_none());
    assert!(path.exists());
}

#[test]
fn workspace_lock_path_survives_attaching_user_storage() {
    let tmp = tempdir().unwrap();
    let storage = Storage::new(tmp.path().join("workspace")).unwrap();
    let guard = storage
        .try_lock_conversation("conv-1", None)
        .unwrap()
        .unwrap();
    let path = storage.lock_file_path("conv-1").unwrap();
    let storage = storage
        .with_user_storage(&tmp.path().join("user"), None, "abc")
        .unwrap();

    assert!(
        storage
            .try_lock_conversation("conv-1", None)
            .unwrap()
            .is_none()
    );
    drop(guard);
    let _guard = storage
        .try_lock_conversation("conv-1", None)
        .unwrap()
        .unwrap();
    assert_eq!(storage.lock_file_path("conv-1").unwrap(), path);
}
