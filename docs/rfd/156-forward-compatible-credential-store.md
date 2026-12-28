# RFD 156: Forward-Compatible Credential Store

- **Status**: Discussion
- **Category**: Design
- **Authors**: jp
- **Date**: 2026-12-25
- **Extends**: [RFD 090]
- **Required by**: [RFD 161]
- **Summary**: Stores every credential as a typed entry in one document, and
  keeps the entries and fields a build does not understand.

## Summary

The credential store keeps every credential JP holds for a user in one document,
as a list of entries that each name their kind.
A build keeps the entries and fields it does not understand and writes them back
unchanged, so a newer `jp` can store a new kind of credential without breaking
an older one.
Moving to this format is the last change to the store that an older build cannot
read.

## Motivation

A `jp` built today fails to load `credentials.json` once a newer build stores a
kind of credential it does not know, and loses every provider login with it.
Secure runner connections need to store a key pair, which is such a kind.

Three properties of the store cause this:

- **Closed set.** A login is one of three variants (`oauth`, `token`,
  `external`), and an entry with a fourth fails the parse of the whole document.
- **Version check.** A document with a higher `version` is refused outright.
  The store raises the version when it holds an `external` login, and would have
  to do the same for every later kind.
- **Dropped fields.** A field the reader does not know is ignored on load and
  gone after the next write, so a token refresh by an older build removes what a
  newer build added.

Builds of different ages share the store, because it is user-global.
A released `jp` and a development build do, and so do worktrees on different
commits.

The format is also shaped for one kind of credential.
Every entry sits under a category, a provider, and a profile, and carries an
account, cooldowns, and a re-login mark.

## Design

### What a user sees

Logging in, listing logins, and logging out do not change.
The first write by a `jp` with this format rewrites `credentials.json` in the
new form.
A `jp` from before this RFD then refuses the store, with the error it already
has for a newer store:

```txt
credential store at <path> was written by a newer version of JP (schema
version 3, this build supports up to 2)
```

That happens once.
From then on, an older `jp` that reads a store from a newer one uses the entries
it understands and keeps the rest.
It leaves an entry it cannot read to the `jp` that stored it:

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
      "email": "jean@example.com",
      "cooldowns": {},
      "generation": 4
    }
  ]
}
```

- The store is one document, `credentials.json`, in the user data directory.
- An entry is a JSON object with a `kind`.
  The kind decides the other fields of the entry, and which of them identify it
  among entries of that kind.
- `next_generation` numbers logins, as it does in version 2.

This RFD defines one kind.
An RFD that needs to store another kind of credential names the kind and its
fields.

| Kind    | Holds                                      | Identified by           |
| ------- | ------------------------------------------ | ----------------------- |
| `login` | A provider login, with the fields a stored | `category`, `provider`, |
|         | login has in version 2. `type` selects     | `profile`               |
|         | `oauth`, `token`, or `external`.           |                         |

### Compatibility rules

1. A build reads versions 1 and 2, and writes version 3 the next time it writes
   the store.
   No command is needed first.
2. A build never writes less than it read.
   It keeps what it does not understand and writes it back unchanged and in
   place:
   - an entry it cannot read in full as its kind, which covers a kind it does
     not know, a `type` it does not know, and a missing field;
   - a field it does not know, on an entry or on the document.
3. A build does not use, change, or remove an entry it cannot read, and leaves
   that to the `jp` that stored it.
   The entry still holds its identity when the build can read the fields that
   identify it.
   The build stores no other entry under that identity, whether a command asks
   for one or a step would create a missing one.
   Where it would report a missing credential, it reports one that a newer `jp`
   stored.
4. A new kind of credential is a new `kind`.
   A new field on an existing kind has to be safe for an older build to carry
   through its own changes to that entry.
   A change that is not, or that gives a field another meaning, is a new kind.
5. `version` covers the document frame, which is `version`, `entries`, and
   `kind`, and it stays at 3.
   No kind and no field raises it.
   A build still refuses a higher version, which only a change to the frame
   would produce.
6. Each stored form has a fixture, and a test loads versions 1, 2, and 3.
   Another test changes one entry of a document that holds an unknown kind and
   unknown fields, and checks that both survive.

### Storage backends

`CredentialBackend` does not change.
A backend stores the document as one unit, and the mutation lock stays a file
lock.
The macOS Keychain backend that [RFD 090] plans stores this document the same
way.

A later backend can keep the secret of each entry in a platform store and leave
a reference in the entry.
That is a new field or a new kind under rule 4, and a build without that backend
keeps such an entry and does not use it.

### In `jp_credentials`

`jp_credentials` owns the document: the three versions it reads, the entries it
preserves, and the `login` kind.
Provider code keeps addressing a login by category, provider, and profile.

## Drawbacks

- **One break.** Every `jp` built before this RFD loses the stored logins once a
  newer build writes the store, and cannot log in again, because a login writes
  the store.
  API keys from the environment still work.
- **A build carries secrets it cannot describe.** A preserved entry is opaque to
  the build that keeps it.
- **Unread entries stay.** An entry stays in the store until a `jp` that reads
  it removes it, or the user edits the file.
- **A name can be taken by an entry a build cannot use.** After a downgrade, a
  login under that name is refused until the newer `jp` removes the entry.

## Alternatives

### A document for each kind

Keys could live in a file of their own beside `credentials.json`.
Nothing breaks today, and the next kind adds a third file.
Each file needs its own format, lock, and platform store item.
Rejected.

### Raise the version for each kind

This is what the store does now.
Every addition takes the stored logins away from every older build.
Rejected.

### Add a field beside `credentials`

A new top-level field could hold keys, and an older build would still read its
logins.
That build ignores the field on load and drops it on its next write, so a token
refresh by an older build would delete the keys.
Rejected.

### Refuse on an unknown kind

A build could refuse a store that holds a kind it does not know, which is always
safe.
Entries do not depend on each other, so a build can use the ones it understands,
and refusing would make every new kind a break again.
Rejected.

### A file for each entry

A directory of small files makes an unknown entry easy to leave alone.
A change to several entries is then no longer one atomic write, and a platform
store would hold many items where it holds one.
Rejected.

### Let a build replace or remove what it cannot read

A login could replace an entry the build cannot read, a logout could remove one
by name, and `jp doctor` could remove entries of an unknown kind by an `id` on
every entry.
Each deletes a credential the build cannot inspect, and skips cleanup that only
the newer `jp` knows about, such as signing out at the provider.
They serve one case, a user who runs an older `jp` after a newer one on the same
machine.
Rejected.
An `id` can be added later as a field, if a use for one appears.

## Non-Goals

- **A platform secret store.** [RFD 090] describes the Keychain backend, and
  this format works with it.
- **Encrypting the document** where it is stored.
- **New kinds.** The RFD that needs one defines it.
- **Managing an entry with a `jp` that cannot read it.** Running an older `jp`
  after a newer one is the user's choice, and the newer `jp` manages what it
  stored.
- **Sharing a store between machines.**

## Risks and Open Questions

### Where `next_generation` lives

The counter belongs to logins and sits on the document.
Moving it would need a place that survives the removal of every login, which an
entry does not give.

## Implementation Plan

### Phase 1: The version 3 document

Read versions 1, 2, and 3, write version 3, apply rules 2 and 3 to what the
build cannot read, and add the fixtures and tests of rule 6.
Logins keep their API.
This phase is the break, and it is the whole change.

## References

- [RFD 090]: the credential store, `CredentialBackend`, and the Keychain
  backend.
- [RFD 144]: the same rules for the stored conversation stream.
- `crates/jp_credentials/src/store.rs`: the store, its version check, and the
  login variants.

[RFD 090]: 090-anthropic-subscription-auth-with-credential-fallback.md
[RFD 144]: 144-stored-conversation-format-compatibility.md
[RFD 161]: 161-secure-runner-connections.md
