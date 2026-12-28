# RFD 156: Forward-Compatible Credential Store

- **Status**: Discussion
- **Category**: Design
- **Authors**: jp
- **Date**: 2026-12-25
- **Extends**: [RFD 090]
- **Required by**: [RFD 161]
- **Summary**: Stores every credential as a typed entry in one document,
  preserving unknown entries and fields across versions.

## Summary

`credentials.json` stores every user credential in a single document as a list
of typed entries, each tagged with a `kind` field.
Any version of `jp` preserves unrecognized entries and unknown fields verbatim
on write, so newer versions can add credential kinds or fields without breaking
older versions.
Migrating to schema version 3 is the final incompatible format change to the
credential store.

## Motivation

Current versions of `jp` fail to load `credentials.json` if a newer version
writes an unrecognized credential type, making every stored provider login
inaccessible.
Secure runner connections need to store cryptographic key pairs, which do not
fit the provider login schema.

Three properties of the current schema cause this failure:

- **Closed login enum.** Each login must be one of three variants (`oauth`,
  `token`, or `external`).
  An entry with any other variant fails deserialization of the entire file.
- **Strict version ceiling.** Loading `credentials.json` rejects any document
  whose `version` exceeds the reader's supported maximum.
  Because `version` increments for new login types such as `external`, adding
  another credential kind forces every older version of `jp` to reject the file.
- **Dropped unknown fields.** Unknown JSON fields are ignored on load and
  omitted on the next write, so a token refresh by an older version of `jp`
  silently deletes fields added by a newer version.

Because `credentials.json` is user-global, different versions of `jp` share the
same file: for example, a released binary alongside a local development build,
or worktrees checked out on different commits.

The current schema also assumes every credential is a provider login nested
under `category`, `provider`, and `profile`, carrying account metadata,
cooldowns, and a re-login marker.

## Design

### User-facing behavior

Logging in, listing logins, and logging out keep their behavior.
The first write by a version of `jp` that supports schema version 3 upgrades
`credentials.json` in place.
Earlier versions of `jp` that only support up to schema version 2 then reject
the file with the existing schema-version error:

```txt
credential store at <path> was written by a newer version of JP (schema
version 3, this build supports up to 2)
```

That upgrade break happens once.
Once `credentials.json` uses schema version 3, any version of `jp` uses the
entries it recognizes and preserves unrecognized entries unchanged.
When a user targets an unrecognized entry by name, `jp` reports that a newer
version wrote it:

```txt
A newer version of JP stored the openai login "work", and this version cannot
read it. Use that version to change or remove it, or pick another name.
```

### Document format

```json
{
  "version": 3,
  "next_generation": 5,
  "entries": [
    {
      "kind": "login",
      "category": "llm",
      "provider": "openai",
      "profile": "work",
      "type": "oauth",
      "access_token": "…",
      "refresh_token": "…",
      "expires_at": "2026-12-25T18:00:00Z",
      "account_id": "…",
      "email": "jean@example.com",
      "cooldowns": {},
      "generation": 4
    }
  ]
}
```

- The store is one document, `credentials.json`, in the user data directory.
- Each entry is a JSON object with a `kind` field.
  The `kind` value determines the remaining fields of the entry and which fields
  uniquely identify it within that kind.
- `next_generation` assigns monotonically increasing generation numbers to
  `login` entries, as in schema version 2.

Schema version 3 initially defines one kind (`login`).
Future proposals that store another credential kind define its `kind` tag,
fields, and identifying keys.

| Kind    | Holds                                                 | Identified by           |
| ------- | ----------------------------------------------------- | ----------------------- |
| `login` | A provider login carrying the version 2 login fields. | `category`, `provider`, |
|         | `type` selects `oauth`, `token`, or `external`.       | `profile`               |

### Compatibility rules

1. **Automatic upgrade on write.** `jp` loads schema versions 1, 2, and 3, and
   writes schema version 3 on the next store mutation without requiring a
   separate migration command.
2. **Lossless preservation.** `jp` preserves every piece of data it cannot parse
   and writes it back unchanged in its original position:
   - any entry that fails to parse as a known kind (including an unknown `kind`,
     an unknown `type`, or a missing required field);
   - any unknown field on an entry or on the top-level document.
3. **Read-only isolation for unreadable entries.** `jp` never uses, modifies, or
   deletes an entry it cannot parse.
   If the entry's identifying fields are readable, that entry still reserves its
   identity: `jp` refuses to create or overwrite another entry with the same
   identity (whether requested explicitly by a command or generated
   automatically when missing), and reports that the credential was stored by a
   newer version of `jp` instead of reporting it as missing.
4. **Additive evolution.** New credential types use a new `kind` value.
   Adding a field to an existing `kind` is allowed only if an older version of
   `jp` can safely preserve that field across its own edits to the entry.
   Any change that breaks that assumption, or changes the meaning of an existing
   field, requires a new `kind`.
5. **Version covers only the document frame.** `version` applies strictly to the
   document frame (`version`, `entries`, and each entry's `kind` tag) and
   remains `3` when new kinds or fields are added.
   `jp` rejects any document with `version > 3`, which only a breaking change to
   the frame would increment.
6. **Compatibility test coverage.** Test fixtures cover schema versions 1, 2,
   and 3 so deserialization of all three versions is tested continuously.
   Round-trip tests mutate a known entry in a document containing both an
   unknown `kind` and unknown fields, verifying that both are written back
   intact.

### Storage backends

`CredentialBackend` continues to store the entire document as a single unit
guarded by a file lock, including the macOS Keychain backend planned in [RFD
090].

A future backend that stores per-entry secrets in a platform secret store can
store a reference in the entry as a new field or `kind` under rule 4.
Versions of `jp` without that backend preserve those entries verbatim without
using them.

### In `jp_credentials`

`jp_credentials` owns schema versions 1 through 3, unknown-entry and
unknown-field preservation, and the `login` kind.
Provider callers continue to address logins by `category`, `provider`, and
`profile`.

## Drawbacks

- **One-time upgrade break.** Once a newer version of `jp` writes schema version
  3, earlier versions can no longer load `credentials.json` or save new logins.
  API keys passed through environment variables continue to work.
- **Opaque preserved entries.** Older versions of `jp` carry unrecognized
  entries on disk without being able to inspect or list them.
- **Unreadable entries persist.** An unrecognized entry remains in
  `credentials.json` until removed by a version of `jp` that understands it, or
  by editing the file directly.
- **Identity collisions after downgrade.** After downgrading `jp`, creating a
  login with the same identity as an unreadable entry is rejected until a newer
  version removes that entry.

## Alternatives

### Separate file per credential kind

Storing keys in a separate file alongside `credentials.json` avoids the one-time
schema upgrade, but every new credential kind would add another file with its
own format, lock, and platform secret-store item.
Rejected.

### Increment `version` for each new kind

Incrementing the top-level `version` on every new credential kind breaks
`credentials.json` for all older versions of `jp` whenever a new kind is added.
Rejected.

### Add a top-level field beside `credentials`

Adding a sibling top-level field for keys would let older versions of `jp` keep
reading their logins, but those versions ignore unknown top-level fields on load
and drop them on write.
A routine token refresh by an older version would silently delete the stored
keys.
Rejected.

### Reject documents with an unknown kind

Refusing to load any document containing an unrecognized `kind` is safe, but
because entries are independent, an older version can use the entries it
recognizes while preserving the rest.
Rejecting the whole document would make every new kind a breaking change.
Rejected.

### One file per entry

Storing each entry as its own file makes unknown entries trivial to leave
untouched, but updates spanning multiple entries lose atomicity and a platform
secret store would have to manage many items instead of one.
Rejected.

### Allow older versions to overwrite or delete unreadable entries

Allowing `login` to overwrite unreadable entries, `logout` to delete them by
name, or `jp doctor` to remove unknown kinds by an entry `id` would let an older
version of `jp` delete credentials it cannot inspect and skip cleanup that only
the newer version understands (such as revoking a session at the provider).
Because this only affects downgrading on the same machine, unreadable entries
remain protected.
Rejected.
An `id` field can be added later under rule 4 if needed.

## Non-Goals

- **Platform secret stores.** [RFD 090] covers the Keychain backend, which
  stores this document unchanged.
- **At-rest encryption.** Encrypting `credentials.json` on disk is out of scope.
- **Additional credential kinds.** Each feature that introduces a new credential
  kind defines its schema separately.
- **Managing unreadable entries from older versions.** Users who downgrade must
  use the newer version of `jp` to modify or delete entries it created.
- **Cross-machine store syncing.** Sharing `credentials.json` across machines is
  not supported.

## Risks and Open Questions

### Top-level placement of `next_generation`

`next_generation` applies only to `login` entries, yet lives at the top level of
the document because the counter must persist even when all `login` entries are
removed.

## Implementation Plan

### Phase 1: Schema version 3 document and lossless preservation

Update `jp_credentials` to read schema versions 1, 2, and 3 and write version 3,
implement rules 2 and 3 for unrecognized entries and unknown fields, and add the
version fixtures and round-trip tests from rule 6 while preserving the existing
login API.
This single phase ships the entire change, including the one-time schema version
upgrade.

## References

- [RFD 090]: Credential store, `CredentialBackend`, and the Keychain backend.
- [RFD 144]: Equivalent compatibility rules for the stored conversation stream.
- `crates/jp_credentials/src/store.rs`: Credential store, schema version check,
  and login variants.

[RFD 090]: 090-anthropic-subscription-auth-with-credential-fallback.md
[RFD 144]: 144-stored-conversation-format-compatibility.md
[RFD 161]: 161-secure-runner-connections.md
