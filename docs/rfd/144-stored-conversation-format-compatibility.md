# RFD 144: Stored Conversation Format Compatibility

- **Status**: Discussion
- **Category**: Decision
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-11-24
- **Required by**: [RFD 066], [RFD 143]
- **Summary**: Sets compatibility rules for stored conversation streams: keep
  existing conversations loadable, never drop unrecognized data, and declare
  required features.

## Summary

Changes to the stored conversation stream must keep every existing conversation
loadable without a migration, and JP must never drop unrecognized data on save.
Each format addition is classified as required or optional, and a conversation
declares the required features it uses in a `format` stream entry.

## Context

Different versions of `jp`, command plugins, and the macOS app read and write
the same conversation files.
Because conversations are committed to Git and opened across checkouts and
machines, files written by one version of `jp` are often opened by an older or
newer one.

JP has no policy for evolving `events.json`.
When JP encounters unrecognized data, its behavior depends on where that data
appears:

| Unrecognized input                                   | On load                                  | On save                         |
| ---------------------------------------------------- | ---------------------------------------- | ------------------------------- |
| Entry with an unrecognized `type` tag                | Preserves raw JSON and ignores the entry | Writes the entry back unchanged |
| `chat_response` with no recognized content key       | Preserves raw JSON and ignores the entry | Writes the entry back unchanged |
| Event overlay with an unrecognized matcher or action | Fails to load the conversation           | None (load failed)              |
| Unrecognized field on a known entry                  | Ignores the field                        | Drops the field                 |

The last row causes silent data loss.
For example, an older version of JP ignores `author` on `chat_request` on load
and drops it on save.

Several RFDs extend the stream: [RFD 065] records attached resources on chat
requests, [RFD 066] moves payloads to a blob store, and [RFD 143] records
content blocks in tool call responses.
Without a shared policy, authors have to decide for each RFD how older versions
of JP handle its additions.

## Decision

These rules govern the stored conversation stream: the entries in `events.json`
and any blobs they reference.
Stored configuration (`base_config.json`, config deltas) and `metadata.json` are
out of scope and keep their existing schema-stripping recovery until a separate
RFD addresses them.

### 1. Existing conversations always load

Every version of JP loads every on-disk format written by earlier versions
without a migration step.
The stream reader keeps accepting an older format until a later change
explicitly removes it with a migration path.
JP may rewrite stored data into a newer format on save, as long as loading does
not require converting the file first.

### 2. Never drop unrecognized data on save

When JP encounters unrecognized data in a conversation stream, it must do one of
two things:

- **Preserve**: retain the raw JSON without interpreting it and write it back
  unchanged on save.
- **Refuse**: fail to load the conversation so it cannot be overwritten.

JP must never load a conversation, discard unrecognized data, and write the
reduced stream back to disk.

### 3. Classify every addition as required or optional

Every RFD that extends the stored stream classifies each addition as
**required** or **optional**:

| Kind         | When to use                                                                                  | Older versions | Storage                                           |
| ------------ | -------------------------------------------------------------------------------------------- | -------------- | ------------------------------------------------- |
| **Required** | Ignoring it causes misinterpretation or corruption (model input, blob references)            | Refuse         | Any format, declared in a `format` entry (rule 4) |
| **Optional** | Older versions can process the conversation without it (display data, cached results, hints) | Preserve       | New entry `type` or a key in the `metadata` map   |

Older versions preserve both optional forms by retaining unrecognized entry
`type` values as raw JSON and keeping `metadata` as an open map.
Optional additions must not add a field directly to an existing entry, because
older versions drop unrecognized fields on save.
A new field on an existing entry is allowed only for derived data that JP
regenerates when missing, or for a required addition declared in a `format`
entry.

### 4. Declare required features in a `format` entry

A conversation declares the required features it uses in a `format` stream
entry:

```json
{
  "type": "format",
  "timestamp": "2026-11-24 10:00:00.0",
  "requires": [
    "blobs"
  ]
}
```

Each required feature gets a short lowercase name, either a single word or a
hyphenated phrase such as `blobs`.
The required features for a stream are the union of all its `format` entries,
regardless of position.
A stream with no `format` entry requires no features, matching all existing
conversations.
`format` entries are global and are never removed when a turn is pruned.

On load, JP reads every `format` entry before parsing any other entry.
If any `format` entry lists an unsupported feature, JP refuses to load the
conversation and reports the missing feature:

```txt
This conversation requires `blobs`, which this version of JP does not support.
Upgrade to a newer version of JP to open it.
```

On save, JP computes which required features the stream uses and appends a
`format` entry for any feature not yet declared.

`format` entries list feature names rather than a monotonic version number
because JP is developed across parallel branches.
Two branches can introduce features without colliding on the next version
number, and a version of JP can support one feature without implementing
another.

### 5. Initial required additions also change a parsed field type

Versions of JP without `format` support preserve `format` entries as
unrecognized entries instead of refusing the conversation.
To ensure those versions fail to load rather than drop data, initial required
additions ([RFD 065], [RFD 066], and [RFD 143]) must also change the JSON type
of a field that older versions parse, such as [RFD 143] changing tool call
response `content` from a string to an array.
[RFD 065] changes the field type without declaring a `format` requirement,
because it shipped before any version of `jp` read `format` entries.
Once versions without `format` support are no longer in use, later proposals can
rely on the `format` entry alone.

### 6. Keep a fixture for every supported format

Any change to a stored format must include a test fixture for the previous
format and a test verifying that the stream reader loads it.
Each fixture stays in the test suite for as long as the stream reader accepts
that format.

## Consequences

- **Older formats accumulate.** The stream reader keeps deserialization paths
  for every previous format until a later change explicitly removes one.
- **Older versions refuse newer conversations.** Users on older versions of JP
  get an error and must upgrade instead of operating on an incomplete
  conversation.
- **Optional data is more verbose on disk.** Storing optional data in a separate
  entry or `metadata` key is less compact than adding a field to an existing
  entry.
- **Pending RFDs that add fields to existing entries need revision.** [RFD 011]
  adds a `notifications` field to chat requests and tool call responses, so it
  must follow rule 3.
- **Existing optional fields stay as-is.** `author` on `chat_request` remains an
  optional field that older versions drop on save.

## Implementation

1. **Read `format` entries.** Recognize `format` entries, check each listed
   feature against the set of supported features (initially empty), and fail
   with the unsupported-feature error when any feature is missing.
   Ship this first on its own so deployed versions stop depending on rule 5
   sooner.
2. **Write `format` entries.** Compute the required features for a conversation
   on save and append a `format` entry for any undeclared feature.
   Ship this with the first RFD that introduces a required feature.

## References

- [RFD 011]: System notifications, which add fields to existing entries.
- [RFD 065]: Attached resources on chat requests.
- [RFD 066]: The blob store.
- [RFD 097]: Stable identifiers for every stream entry.
- [RFD 143]: Content blocks in tool call responses.
- `crates/jp_conversation/src/stream/entry.rs`: Preservation of unrecognized
  stream entries.
- `crates/jp_conversation/src/patch.rs`: Event overlays, which fail to load on
  an unrecognized matcher or action.
- `crates/jp_conversation/src/compat.rs`: Recovery of stored configuration.

[RFD 011]: 011-system-notification-queue.md
[RFD 065]: 065-typed-resource-model-for-attachments.md
[RFD 066]: 066-content-addressable-blob-store.md
[RFD 097]: 097-stable-event-identifiers.md
[RFD 143]: 143-content-blocks-in-the-conversation-stream.md
