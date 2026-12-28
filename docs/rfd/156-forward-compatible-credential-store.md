# RFD 156: Forward-Compatible Credential Store

- **Status**: Discussion
- **Category**: Design
- **Authors**: jp
- **Date**: 2026-12-25
- **Extends**: [RFD 090]
- **Summary**: Stores every credential as a typed entry in one document and
  preserves unknown entries and fields across writes.

## Summary

The credential store holds every user credential in a single JSON document as a
list of entries, each tagged with a `kind` field.
When `jp` writes the store, it preserves unrecognized entries and unknown fields
unchanged so newer versions of `jp` can store new credential kinds without
breaking older versions.
Schema version 3 is the last breaking change to the store format for adding new
credential kinds.

## Motivation

Current versions of `jp` fail to load `credentials.json` as soon as a newer
version stores an unrecognized credential kind, which blocks access to every
stored provider login.
For example, secure runner connections need to store a key pair, which does not
fit the existing login schema.

Three properties of the current store cause this:

- **Closed variant set.** A login is one of three variants (`oauth`, `token`,
  `external`), and an entry with a fourth variant causes parsing of the entire
  document to fail.
- **Strict version check.** A document with a higher `version` is rejected
  outright.
  The store raises `version` when it stores an `external` login and would have
  to bump `version` again for every new credential kind.
- **Dropped fields.** Unknown fields are ignored on load and omitted on write,
  so a token refresh by an older version of `jp` drops fields that a newer
  version added.

Because `credentials.json` is user-global, different versions of `jp` share the
same file, such as a released binary alongside a development build or checkouts
across Git worktrees on different commits.

The current format is also shaped for a single kind of credential.
Every entry sits under a category, a provider, and a profile, and carries an
account identity, quota cooldowns, and a re-login flag.

## Design

### What a user sees

Logging in, listing logins, and logging out behave unchanged.
The first write by a version of `jp` that supports schema version 3 upgrades
`credentials.json` to version 3.
Older versions of `jp` (supporting up to version 2) then reject the store with
the existing schema-version error:

```txt
credential store at <path> was written by a newer version of JP (schema
version 3, this build supports up to 2)
```

That break happens once.
From version 3 onward, an older version of `jp` reading a store written by a
newer version uses the entries it recognizes and preserves the rest unchanged.
When an entry uses an unrecognized login `type`, trying to use, modify, or
remove it leaves the entry intact and reports:

```txt
A newer version of JP stored the openai login "work", and this version cannot
read it. Use that version to change or remove it, or pick another name.
```

### The document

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
      "email": "bart@example.com",
      "cooldowns": {},
      "generation": 4
    }
  ]
}
```

- The store is one document, `credentials.json`, in the user data directory.
- Each entry is a JSON object with a `kind` field.
  The `kind` value determines the schema and identity fields of the entry.
- `next_generation` assigns incrementing `generation` numbers to `login` entries
  for the stale-write guard, as in version 2.

Schema version 3 defines one entry kind.
Later proposals that store additional credential types define their own `kind`
name, fields, and identity key.

| Kind    | Holds                                     | Identified by           |
| ------- | ----------------------------------------- | ----------------------- |
| `login` | A provider login with the same fields as  | `category`, `provider`, |
|         | version 2 (`type` is `oauth`, `token`, or | `profile`               |
|         | `external`).                              |                         |

### Compatibility rules

1. `jp` reads schema versions 1, 2, and 3, and upgrades the document to version
   3 on the next write.
   No manual migration command is required.
2. `jp` never drops data it does not recognize.
   When rewriting the store, it writes back unchanged and in place:
   - any entry it cannot fully deserialize into a known `kind` (including an
     unrecognized `kind`, an unknown `type`, or a missing required field);
   - any unrecognized field on an entry or at the top level of the document.
     In-place updates to a readable entry that keep its identity and
     `generation` (such as token rotation or cooldown updates) preserve its
     unrecognized fields, whereas removing or replacing an entry (logout or a
     new login) discards the previous entry in full.
3. `jp` never uses, modifies, or removes an entry it cannot deserialize, and
   leaves those operations to the version of `jp` that stored it.
   If `jp` can still read the identity fields of the entry (such as `category`,
   `provider`, and `profile` for a `login`), that identity remains reserved:
   - `jp` checks reserved identities before starting interactive or external
     credential acquisition, and rechecks under the store mutation lock before
     persisting, refusing to create or store another entry under that identity.
   - Wherever an operation enumerates or selects from stored profiles (`logout`
     without `--name`, bare-name classification, and store-backed bare
     `subscription` selectors), reserved `login` entries count as stored
     profiles so mixed profiles remain ambiguous and a sole unreadable profile
     does not report as missing.
     Flows that do not consult the store (such as an inherited runtime login)
     are unaffected.
   - For an unrecognized `type`, `jp` reports that a newer version of `jp`
     stored the entry; for a known `type` whose fields fail deserialization,
     `jp` reports that the stored entry is malformed while still preserving and
     reserving it.
4. `kind` defines an entry's identity namespace.
   Credentials with a distinct identity key use a new `kind` value.
   Adding a field to an existing `kind` is allowed only if an older version of
   `jp` can safely preserve that field unchanged while modifying the rest of the
   entry.
   An incompatible payload change that preserves the same identity (such as a
   new login secret format under `category`, `provider`, and `profile`) uses a
   new `type` variant within that `kind` so rule 3 continues to reserve its
   name; changing the identity fields themselves requires a new `kind`.
5. The `version` field covers only the top-level document structure (`version`,
   `entries`, and the `kind` tag on each entry) and remains `3`.
   Adding a new `kind` or entry field does not increment `version`.
   `jp` still rejects any document with a `version` higher than 3, which only a
   breaking change to that top-level structure would require.
6. Each schema version (1, 2, and 3) has a test fixture verified to load.
   A round-trip test modifies one known entry in a document containing an
   unknown `kind` and unknown fields, and asserts that both are preserved
   unchanged.
   Unnamed `logout` and store-backed bare `subscription` tests cover mixed
   readable and unreadable profiles for the same provider.

### Storage backends

`CredentialBackend` does not change.
A backend stores the document as one unit, and the mutation lock stays a file
lock.
The macOS Keychain backend described in [RFD 090] can store this document in the
same way.

A future backend can store the secret for each entry in a platform secret store
and leave only a reference in the document.
Under rule 4, that uses a new field or a new `type` under `login` (or a new
`kind` when the identity key differs), so versions of `jp` without that backend
preserve the entry unchanged without trying to use it.

### In `jp_credentials`

`jp_credentials` owns the store document: reading versions 1 through 3,
preserving unknown entries and fields, and handling the `login` kind.
Provider code continues to address logins by category, provider, and profile,
with profile lookup distinguishing readable, reserved-unreadable, and absent
profiles.
Looking up a reserved-unreadable profile surfaces the reservation error rather
than `None`, so callers never fall back to a same-name configuration mapping or
alternate credential.

## Drawbacks

- **One-time breaking upgrade.** Versions of `jp` supporting only schema
  versions 1 and 2 cannot load `credentials.json` after a newer version writes
  version 3, and cannot log in because logging in writes the store.
  Auth chains that do not reference stored profiles (such as the default
  `["api_key"]` chain) continue to work.
- **Opaque preserved secrets.** Older versions of `jp` carry and rewrite unknown
  entries without being able to inspect or describe the secrets inside them.
- **Unrecognized entries remain on disk.** An unreadable entry stays in
  `credentials.json` until a version of `jp` that recognizes it removes it, or
  the user edits the file manually.
- **Reserved profile names after a downgrade.** If an unreadable entry claims a
  profile name, older versions of `jp` refuse to overwrite or reuse that name
  until the newer version removes the entry.

## Alternatives

### One file per credential kind

Key pairs could live in their own file beside `credentials.json`.
Existing versions of `jp` would keep working without a migration, but every new
credential kind would add another file with its own schema, lock, and platform
secret store item.
Rejected.

### Increment the schema version for each kind

Version 2 uses this approach.
Every new credential kind breaks all older versions of `jp`, so they cannot read
existing provider logins.
Rejected.

### Add a top-level field beside `credentials`

A new top-level field in version 2 could hold key pairs while older versions of
`jp` continue reading `credentials`.
Older versions ignore unknown fields on load and omit them on write, so a token
refresh from an older version would silently delete the stored keys.
Rejected.

### Reject documents containing an unknown kind

`jp` could reject the entire store whenever it encounters an unrecognized
`kind`.
That is safe, but entries are independent of each other, so `jp` can safely use
the entries it recognizes.
Rejecting the whole document would make every new credential kind a breaking
change for older versions of `jp`.
Rejected.

### One file per entry

Storing each entry as its own file in a directory makes unknown entries easy to
leave untouched.
Updating multiple entries would not be a single atomic write, and a platform
secret store would have to manage many separate items instead of one document.
Rejected.

### Allow replacing or removing unreadable entries

A login command could overwrite an unreadable entry, logout could remove it by
name, and `jp doctor` could delete entries of an unknown kind using a shared
`id` field on every entry.
Each option deletes a credential that the older version of `jp` cannot inspect
and skips cleanup that only the newer version knows how to perform, such as
signing out at the provider.
These commands would only serve a user running an older version of `jp` after a
newer one on the same machine.
Rejected.
An `id` field can still be added later if a real need arises.

## Non-Goals

- **Platform secret store integration.** [RFD 090] describes the macOS Keychain
  backend, and schema version 3 works with it unchanged.
- **Encrypting the document at rest.**
- **Defining additional credential kinds.** Each feature that needs a new kind
  defines it in its own RFD.
- **Managing unreadable entries from older versions.** Older versions of `jp`
  preserve entries they cannot deserialize.
  The newer version that created an entry manages it.
- **Sharing a credential store across machines.**

## Risks and Open Questions

### Top-level placement of `next_generation`

`next_generation` is specific to `login` entries, yet it lives at the top level
of the document.
Storing the counter on individual entries would lose it whenever all logins are
removed, and the stale-write guard requires the counter to persist across
removals.

## Implementation Plan

### Phase 1: The version 3 document

Read schema versions 1, 2, and 3, write version 3, preserve unknown entries and
fields and reserve unreadable entry identities (rules 2 and 3), and add the
fixtures and tests from rule 6.
This single phase delivers the entire change, including the one-time upgrade to
version 3.

## References

- [RFD 090]: the credential store, `CredentialBackend`, and the Keychain
  backend.
- [RFD 144]: the same rules for the stored conversation stream.
- `crates/jp_credentials/src/store.rs`: the store, its version check, and the
  login variants.

[RFD 090]: 090-anthropic-subscription-auth-with-credential-fallback.md
[RFD 144]: 144-stored-conversation-format-compatibility.md
