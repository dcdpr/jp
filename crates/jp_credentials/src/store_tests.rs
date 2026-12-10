use camino_tempfile::Utf8TempDir;
use datetime_literal::datetime;
use jp_storage::resource_lock::InMemoryResourceLocker;
use test_log::test;

use super::*;

fn token_credential(token: &str) -> StoredCredential {
    StoredCredential {
        secret: CredentialSecret::Token {
            token: token.to_owned(),
        },
        account_id: Some("11111111-1111-1111-1111-111111111111".to_owned()),
        email: Some("jean@example.com".to_owned()),
        cooldowns: BTreeMap::new(),
        needs_relogin: false,
        generation: 0,
    }
}

/// The generation a profile is stored at, which its guarded writes must match.
fn generation_of(store: &CredentialStore, profile: &str) -> u64 {
    store.load().unwrap().profiles("llm", "anthropic").unwrap()[profile].generation
}

fn file_store(dir: &Utf8TempDir) -> CredentialStore {
    CredentialStore::new(
        Arc::new(FsCredentialBackend::new(dir.path().join(STORE_FILENAME))),
        Arc::new(FsResourceLocker::new(dir.path().to_owned())),
    )
}

fn memory_store() -> CredentialStore {
    CredentialStore::new(
        Arc::new(InMemoryCredentialBackend::new()),
        Arc::new(InMemoryResourceLocker::new()),
    )
}

/// The stores that must behave identically through `CredentialStore`.
fn stores() -> Vec<(&'static str, CredentialStore, Option<Utf8TempDir>)> {
    let dir = Utf8TempDir::new().unwrap();
    let file = file_store(&dir);
    vec![("fs", file, Some(dir)), ("memory", memory_store(), None)]
}

#[test]
fn external_login_registration_round_trips_without_tokens() {
    let raw = r#"{"version":2,"next_generation":1,"credentials":{"llm":{"anthropic":{"sub":{"type":"external","directory":"/accounts/sub","account_id":null,"email":"first@example.com","cooldowns":{},"generation":0}}}}}"#;
    let document = decode(raw, "test").unwrap();
    assert_eq!(serde_json::to_string(&document).unwrap(), raw);
}

#[test]
fn auth_lock_excludes_other_lifecycle_operations_but_not_store_updates() {
    let store = memory_store();
    let guard = store.try_lock_auth().unwrap();
    assert!(
        matches!(store.try_lock_auth(), Err(StoreError::Rejected(message)) if message == "another login or logout is in progress")
    );
    store
        .mutate(|document| {
            document.insert_profile("llm", "anthropic", "sub", token_credential("test-token"));
            Ok(())
        })
        .unwrap();
    assert_eq!(store.load().unwrap().iter().count(), 1);
    drop(guard);
    let _guard = store.try_lock_auth().unwrap();
}

#[test]
fn registering_external_login_upgrades_a_version_one_store() {
    let mut document = decode(r#"{"version":1,"credentials":{}}"#, "test").unwrap();
    let credential = StoredCredential {
        secret: CredentialSecret::External {
            directory: "/accounts/sub".into(),
        },
        account_id: None,
        email: None,
        cooldowns: BTreeMap::new(),
        needs_relogin: false,
        generation: 0,
    };
    document.insert_profile("llm", "anthropic", "sub", credential);
    assert_eq!(document.version, 2);
}

#[test]
fn test_load_missing_store_is_empty() {
    for (name, store, _dir) in stores() {
        let document = store.load().unwrap();
        assert_eq!(document.iter().count(), 0, "store: {name}");
    }
}

#[test]
fn test_mutate_roundtrip() {
    for (name, store, _dir) in stores() {
        store
            .mutate(|document| {
                document.insert_profile("llm", "anthropic", "personal", token_credential("sk-a"));
                Ok(())
            })
            .unwrap();

        let document = store.load().unwrap();
        let profiles = document.profiles("llm", "anthropic").unwrap();
        assert_eq!(profiles.len(), 1, "store: {name}");
        assert_eq!(
            profiles["personal"].secret,
            CredentialSecret::Token {
                token: "sk-a".to_owned()
            },
            "store: {name}"
        );
    }
}

#[test]
fn test_mutate_error_leaves_store_untouched() {
    for (name, store, _dir) in stores() {
        store
            .mutate(|document| {
                document.insert_profile("llm", "anthropic", "personal", token_credential("sk-a"));
                Ok(())
            })
            .unwrap();

        let result = store.mutate(|document| {
            document.remove_profile("llm", "anthropic", "personal");
            Err::<(), _>(StoreError::Rejected("nope".to_owned()))
        });

        assert!(result.is_err(), "store: {name}");
        let document = store.load().unwrap();
        assert!(
            document.profiles("llm", "anthropic").is_some(),
            "store: {name}"
        );
    }
}

#[test]
fn test_remove_profile_prunes_empty_maps() {
    let mut document = StoreDocument::default();
    document.insert_profile("llm", "anthropic", "personal", token_credential("sk-a"));

    let removed = document.remove_profile("llm", "anthropic", "personal");
    assert!(removed.is_some());
    assert!(document.profiles("llm", "anthropic").is_none());
    assert_eq!(document.iter().count(), 0);

    assert!(
        document
            .remove_profile("llm", "anthropic", "personal")
            .is_none()
    );
}

#[test]
fn test_rejects_newer_schema_version() {
    let dir = Utf8TempDir::new().unwrap();
    std::fs::write(
        dir.path().join(STORE_FILENAME),
        r#"{"version": 3, "credentials": {}}"#,
    )
    .unwrap();

    let error = file_store(&dir).load().unwrap_err();
    assert!(matches!(error, StoreError::NewerVersion { found: 3, .. }));
}

#[test]
fn test_rejects_malformed_store() {
    let dir = Utf8TempDir::new().unwrap();
    std::fs::write(dir.path().join(STORE_FILENAME), "not json").unwrap();

    let error = file_store(&dir).load().unwrap_err();
    assert!(matches!(error, StoreError::Malformed { .. }));
}

#[test]
fn test_wire_format_matches_rfd_shape() {
    // The exact document shape from RFD 090's Credential store section.
    let raw = r#"{
        "version": 1,
        "credentials": {
            "llm": {
                "anthropic": {
                    "personal": {
                        "type": "oauth",
                        "access_token": "at",
                        "refresh_token": "rt",
                        "expires_at": "2026-07-03T12:00:00Z",
                        "account_id": "11111111-1111-1111-1111-111111111111",
                        "email": "jean@example.com",
                        "cooldowns": {}
                    },
                    "ci": {
                        "type": "token",
                        "token": "sk-ant-xxx",
                        "account_id": null,
                        "email": null,
                        "cooldowns": {}
                    }
                }
            }
        }
    }"#;

    let document: StoreDocument = serde_json::from_str(raw).unwrap();
    let profiles = document.profiles("llm", "anthropic").unwrap();

    assert_eq!(profiles["personal"].secret, CredentialSecret::Oauth {
        access_token: "at".to_owned(),
        refresh_token: "rt".to_owned(),
        expires_at: datetime!(2026-07-03 12:00:00 Z),
    });
    assert_eq!(profiles["ci"].secret, CredentialSecret::Token {
        token: "sk-ant-xxx".to_owned()
    });
    assert_eq!(profiles["ci"].account_id, None);
    assert!(!profiles["ci"].needs_relogin);

    // Round-trips without dropping fields.
    let serialized = serde_json::to_value(&document).unwrap();
    let reparsed: StoreDocument = serde_json::from_value(serialized).unwrap();
    assert_eq!(reparsed, document);
}

#[test]
fn test_active_cooldown_scoping() {
    let mut credential = token_credential("sk-a");
    let now = datetime!(2026-07-03 12:00:00 Z);
    let future = datetime!(2026-07-03 13:00:00 Z);
    let past = datetime!(2026-07-03 11:00:00 Z);

    // No cooldowns: nothing matches.
    assert_eq!(credential.active_cooldown("claude-opus-4-6", now), None);

    // A model-family scope only blocks that family.
    credential.cooldowns.insert("opus".to_owned(), future);
    assert_eq!(
        credential.active_cooldown("claude-opus-4-6", now),
        Some(("opus", future))
    );
    assert_eq!(credential.active_cooldown("claude-haiku-4-5", now), None);

    // An expired cooldown no longer matches.
    credential.cooldowns.insert("opus".to_owned(), past);
    assert_eq!(credential.active_cooldown("claude-opus-4-6", now), None);

    // The account scope blocks every model.
    credential.cooldowns.insert("account".to_owned(), future);
    assert_eq!(
        credential.active_cooldown("claude-haiku-4-5", now),
        Some(("account", future))
    );

    // A spent extra-usage allowance is account-wide too, not a model family.
    let mut overage = token_credential("sk-b");
    overage.cooldowns.insert("overage".to_owned(), future);
    assert_eq!(
        overage.active_cooldown("claude-haiku-4-5", now),
        Some(("overage", future))
    );

    // Claude Code reports a spent Fable allowance as
    // `seven_day_overage_included`, while the login still serves other models,
    // so that window is not account-wide.
    let mut included = token_credential("sk-c");
    included
        .cooldowns
        .insert("seven_day_overage_included".to_owned(), future);
    assert_eq!(included.active_cooldown("claude-haiku-5-5", now), None);
}

// A family's usage window, as Claude Code reports it, leaves the login's other
// families available.
#[test]
fn test_a_family_window_cools_down_only_that_family() {
    let mut credential = token_credential("sk-a");
    let now = datetime!(2026-07-03 12:00:00 Z);
    let future = datetime!(2026-07-03 13:00:00 Z);
    credential
        .cooldowns
        .insert("seven_day_fable".to_owned(), future);

    assert_eq!(
        credential.active_cooldown("claude-fable-5-2", now),
        Some(("seven_day_fable", future))
    );
    assert_eq!(credential.active_cooldown("claude-opus-5-5", now), None);
}

// Overlapping cooldown windows keep the credential unavailable until the latest
// window covering the model expires, regardless of scope sort order.
#[test]
fn test_overlapping_cooldowns_report_the_latest_covering_window() {
    let mut credential = token_credential("sk-a");
    let now = datetime!(2026-07-03 12:00:00 Z);
    let five_hour = datetime!(2026-07-03 12:30:00 Z);
    let seven_day_opus = datetime!(2026-07-05 12:00:00 Z);
    credential
        .cooldowns
        .insert("five_hour".to_owned(), five_hour);
    credential
        .cooldowns
        .insert("seven_day_opus".to_owned(), seven_day_opus);

    assert_eq!(
        credential.active_cooldown("claude-opus-4-6", now),
        Some(("seven_day_opus", seven_day_opus))
    );
    assert_eq!(
        credential.active_cooldown("claude-haiku-4-5", now),
        Some(("five_hour", five_hour))
    );
}

#[test]
fn test_cooldown_until_policy() {
    let now = datetime!(2026-07-03 12:00:00 Z);

    // No reported timing: the fixed default applies.
    assert_eq!(cooldown_until(None, now), now + DEFAULT_COOLDOWN);

    // Timing already in the past says nothing about the future window.
    let past = datetime!(2026-07-03 11:00:00 Z);
    assert_eq!(cooldown_until(Some(past), now), now + DEFAULT_COOLDOWN);

    // Reported timing wins when it is in the future.
    let reset = datetime!(2026-07-03 17:00:00 Z);
    assert_eq!(cooldown_until(Some(reset), now), reset);

    // A misparsed far-future timestamp cannot brick the profile.
    let absurd = datetime!(2030-01-01 00:00:00 Z);
    assert_eq!(cooldown_until(Some(absurd), now), now + MAX_COOLDOWN);
}

#[test]
fn test_record_cooldown_and_relogin() {
    for (name, store, _dir) in stores() {
        store
            .mutate(|document| {
                document.insert_profile("llm", "anthropic", "personal", token_credential("sk-a"));
                Ok(())
            })
            .unwrap();

        let generation = generation_of(&store, "personal");

        let until = datetime!(2026-07-03 13:00:00 Z);
        let outcome = store
            .record_cooldown("llm", "anthropic", "personal", generation, "opus", until)
            .unwrap();
        assert_eq!(outcome, UpdateOutcome::Updated, "store: {name}");

        let document = store.load().unwrap();
        let credential = &document.profiles("llm", "anthropic").unwrap()["personal"];
        assert_eq!(credential.cooldowns["opus"], until, "store: {name}");
        assert!(!credential.needs_relogin, "store: {name}");

        // A shorter window never shortens a recorded cooldown: a process
        // that saw the longer one must not be undercut.
        let shorter = datetime!(2026-07-03 12:30:00 Z);
        store
            .record_cooldown("llm", "anthropic", "personal", generation, "opus", shorter)
            .unwrap();
        let document = store.load().unwrap();
        assert_eq!(
            document.profiles("llm", "anthropic").unwrap()["personal"].cooldowns["opus"],
            until,
            "store: {name}"
        );

        // Re-login state is independent of cooldowns.
        store
            .mark_needs_relogin("llm", "anthropic", "personal", generation)
            .unwrap();
        let document = store.load().unwrap();
        let credential = &document.profiles("llm", "anthropic").unwrap()["personal"];
        assert!(credential.needs_relogin, "store: {name}");
        assert_eq!(credential.cooldowns["opus"], until, "store: {name}");

        // A chain entry with no stored profile has nothing to record
        // against, and that is not an error.
        let outcome = store
            .record_cooldown("llm", "anthropic", "absent", 0, "account", until)
            .unwrap();
        assert_eq!(outcome, UpdateOutcome::Missing, "store: {name}");
    }
}

/// A login replacing a profile raises its generation, and a refresh rotating
/// the same credential's tokens does not.
///
/// The distinction is what lets a request tell "my credential was replaced"
/// from "my credential's access token was renewed".
#[test]
fn test_only_a_replacement_raises_the_generation() {
    for (name, store, _dir) in stores() {
        store
            .mutate(|document| {
                document.insert_profile("llm", "anthropic", "personal", token_credential("sk-a"));
                Ok(())
            })
            .unwrap();
        assert_eq!(generation_of(&store, "personal"), 0, "store: {name}");

        store
            .mutate(|document| {
                let credential = document
                    .profile_mut("llm", "anthropic", "personal")
                    .unwrap();
                credential.secret = CredentialSecret::Token {
                    token: "sk-rotated".to_owned(),
                };
                Ok(())
            })
            .unwrap();
        assert_eq!(
            generation_of(&store, "personal"),
            0,
            "a rotation is the same credential: {name}"
        );

        store
            .mutate(|document| {
                document.insert_profile("llm", "anthropic", "personal", token_credential("sk-b"));
                Ok(())
            })
            .unwrap();
        assert_eq!(
            generation_of(&store, "personal"),
            1,
            "a login replaces the credential: {name}"
        );
    }
}

/// State recorded by a request that ran under a replaced credential must not
/// land on the credential that replaced it.
///
/// A user whose token was refused re-logs in while the failing request is still
/// in flight; without the guard, that request's `401` marks the fresh
/// credential as needing another login.
#[test]
fn test_a_replaced_profile_does_not_inherit_the_old_credentials_state() {
    for (name, store, _dir) in stores() {
        store
            .mutate(|document| {
                document.insert_profile("llm", "anthropic", "personal", token_credential("sk-old"));
                Ok(())
            })
            .unwrap();
        let resolved_at = generation_of(&store, "personal");

        // The user logs in again while a request under `sk-old` is in flight.
        store
            .mutate(|document| {
                document.insert_profile("llm", "anthropic", "personal", token_credential("sk-new"));
                Ok(())
            })
            .unwrap();

        let relogin = store
            .mark_needs_relogin("llm", "anthropic", "personal", resolved_at)
            .unwrap();
        let cooldown = store
            .record_cooldown(
                "llm",
                "anthropic",
                "personal",
                resolved_at,
                "account",
                datetime!(2026-07-03 13:00:00 Z),
            )
            .unwrap();

        assert_eq!(relogin, UpdateOutcome::Superseded, "store: {name}");
        assert_eq!(cooldown, UpdateOutcome::Superseded, "store: {name}");

        let document = store.load().unwrap();
        let credential = &document.profiles("llm", "anthropic").unwrap()["personal"];
        assert!(!credential.needs_relogin, "store: {name}");
        assert!(credential.cooldowns.is_empty(), "store: {name}");
        assert_eq!(
            credential.secret,
            CredentialSecret::Token {
                token: "sk-new".to_owned()
            },
            "store: {name}"
        );
    }
}

/// A logout followed by a login under the same name is a replacement too.
///
/// The removal takes the old credential's generation with it, so a counter kept
/// per profile would start over and hand the new credential the value the
/// in-flight request resolved at.
#[test]
fn test_a_removed_and_restored_profile_does_not_inherit_the_old_credentials_state() {
    for (name, store, _dir) in stores() {
        store
            .mutate(|document| {
                document.insert_profile("llm", "anthropic", "personal", token_credential("sk-old"));
                Ok(())
            })
            .unwrap();
        let resolved_at = generation_of(&store, "personal");

        // The user logs out and back in while a request under `sk-old` is in
        // flight.
        store
            .mutate(|document| {
                document.remove_profile("llm", "anthropic", "personal");
                Ok(())
            })
            .unwrap();
        store
            .mutate(|document| {
                document.insert_profile("llm", "anthropic", "personal", token_credential("sk-new"));
                Ok(())
            })
            .unwrap();

        let relogin = store
            .mark_needs_relogin("llm", "anthropic", "personal", resolved_at)
            .unwrap();
        let cooldown = store
            .record_cooldown(
                "llm",
                "anthropic",
                "personal",
                resolved_at,
                "account",
                datetime!(2026-07-03 13:00:00 Z),
            )
            .unwrap();

        assert_eq!(relogin, UpdateOutcome::Superseded, "store: {name}");
        assert_eq!(cooldown, UpdateOutcome::Superseded, "store: {name}");

        let document = store.load().unwrap();
        let credential = &document.profiles("llm", "anthropic").unwrap()["personal"];
        assert!(!credential.needs_relogin, "store: {name}");
        assert!(credential.cooldowns.is_empty(), "store: {name}");
    }
}

#[cfg(unix)]
#[test]
fn test_store_file_permissions() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = Utf8TempDir::new().unwrap();

    file_store(&dir)
        .mutate(|document| {
            document.insert_profile("llm", "anthropic", "personal", token_credential("sk-a"));
            Ok(())
        })
        .unwrap();

    let mode = std::fs::metadata(dir.path().join(STORE_FILENAME))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}
