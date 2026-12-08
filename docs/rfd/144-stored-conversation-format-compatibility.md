# RFD 144: Stored Conversation Format Compatibility

- **Status**: Discussion
- **Category**: Decision
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-11-24
- **Required by**: [RFD 066], [RFD 143], [RFD 065]
- **Summary**: Requires stored-stream changes to keep old conversations
  loadable, never drop data on save, and name required additions in `format`
  entries.

## Summary

A change to the stored conversation stream keeps every existing conversation
loadable without a migration, and never lets a build save a conversation with
less than it loaded.
Each addition to the format is declared required or optional, and a conversation
names the required additions it uses in a `format` stream entry.

## Context

A conversation is a set of files that outlive the build that wrote them.
They are committed to Git, opened from other checkouts and machines, and read by
builds of different ages, by command plugins, and by the macOS app.

JP has no rule for changing what `events.json` holds.
A build that encounters something it does not know does one of three things,
depending on where it encounters it:

| A build encounters                                   | It                                       | When it saves                       |
| ---------------------------------------------------- | ---------------------------------------- | ----------------------------------- |
| An entry with a `type` it does not know              | Keeps the raw JSON and ignores the entry | The entry is written back unchanged |
| A `chat_response` with no content key it knows       | The same                                 | The same                            |
| An overlay with a matcher or action it does not know | Fails to load the conversation           | Nothing is saved                    |
| A field it does not know on an entry it does know    | Ignores the field                        | The field is gone                   |

The last row is how the format has grown so far: `author` on a chat request is
an optional field, and a build from before it drops it on save.
That loss is silent.

Several RFDs change the stream.
[RFD 143] records content blocks in tool call responses, [RFD 066] moves
payloads to a blob store, and [RFD 065] records attached resources on requests.
Each had to decide on its own what an older build does with the new data.

## Decision

These rules cover the conversation stream: the entries in `events.json` and the
blobs they reference.

### 1. Existing conversations always load

A build loads every form of the stream that an earlier build wrote.
No migration step and no command is needed before a conversation can be used.

A reader keeps an older form until an RFD removes that form by name and says how
existing conversations are converted.
A change may rewrite stored data into a newer form when a conversation is next
written; it may not require that before loading.

### 2. A build never saves less than it loaded

A build that encounters stored data it does not understand does one of two
things:

- **Preserve**: keep the data unread, and write it back unchanged.
- **Refuse**: fail to load the conversation, so that it cannot save it.

It never loads the conversation, drops the data, and saves.

### 3. Every addition is required or optional

An RFD that adds to the stored stream says which kind the addition is:

| Kind         | Meaning                                                                   | Examples                                     | A build without it |
| ------------ | ------------------------------------------------------------------------- | -------------------------------------------- | ------------------ |
| **Required** | A build that does not understand it would act wrongly on the conversation | Content the model received, a blob reference | Refuses            |
| **Optional** | A build can work on the conversation correctly without it                 | Display data, cached results, hints          | Preserves          |

### 4. How each kind is stored

| Kind     | Stored as                                             |
| -------- | ----------------------------------------------------- |
| Optional | A new entry `type`, or a key in an event's `metadata` |
| Required | Named in a `format` entry (rule 5)                    |

Both optional forms are preserved by every build today: an unknown entry `type`
is kept as raw JSON, and `metadata` is an open map.

A new field on an existing entry is neither optional form.
A build without it ignores the field and drops it on save.
Such a field is allowed for data JP rebuilds when it is missing, or as a
required addition, named in a `format` entry so that a build without it refuses.

### 5. The `format` entry

A conversation names the required additions it uses in a stream entry:

```json
{
  "type": "format",
  "timestamp": "2026-11-24 10:00:00.0",
  "requires": [
    "blobs"
  ]
}
```

- **Names.** The RFD that makes a required addition names it, with a short
  lowercase word or hyphenated phrase.

- **Reading.** A build reads every `format` entry in a stream before any other
  entry.
  If one names a requirement the build does not implement, the build stops and
  says which:

  ```txt
  This conversation needs `blobs`, which this build of jp does not support.
  It was written by a newer jp.
  ```

- **Writing.** When a conversation is written, JP works out which requirements
  its content uses and appends a `format` entry for any the stream does not name
  yet.

- **Position.** Where the entry sits does not matter, and a stream's
  requirements are the union of its `format` entries.
  The entries are never removed with a turn.

- **Absence.** A stream with no `format` entry requires nothing, which is every
  conversation that exists today.

A build from before this RFD preserves the entry, as it does any entry `type` it
does not know.

Requirements are names and not a version number because JP is developed on
parallel branches.
Two branches can each add a requirement without both claiming the next number,
and a build can implement one without the other.

### 6. The first required additions also change a field's form

A build from before this RFD does not read `format` entries.
For that build to refuse, a required addition also has to make the stream fail
to parse: it changes the form of a field the build reads, the way [RFD 143]
turns a response's `content` from a string into an array.

[RFD 066], [RFD 143], and [RFD 065] do both.
A later RFD may rely on the `format` entry alone, and says why builds from
before this RFD are no longer a concern when it does.

### 7. Stored forms have fixtures

An RFD that changes a stored form adds a fixture of the form as it was stored
before the change, with a test that it loads.
A fixture stays for as long as the reader accepts its form.

## Consequences

- **Older forms accumulate.** The reader carries every form until an RFD removes
  one.
- **An older build stops on a newer conversation.** The user sees an error and
  has to upgrade.
  JP prefers that to an older build continuing on part of a conversation.
- **Optional data is less convenient to add.** It is an entry or a `metadata`
  key, where a struct field would have been shorter.
- **RFDs that add a field to an existing entry are revised.** [RFD 011] adds a
  `notifications` field to chat requests and tool call responses; it chooses one
  of the forms in rule 4.
- **Fields that already shipped stay.** `author` remains an optional field that
  older builds drop.
- **Stored configuration is not covered.** `jp_conversation::compat` recovers a
  stored config by removing what the current schema does not have, which is the
  load-drop-save that rule 2 forbids for the stream.
  `base_config.json`, config deltas, and `metadata.json` keep their own rules
  until an RFD takes them up.

## Implementation

1. **Read `format` entries.** Recognize the entry, check its names against the
   requirements this build implements (none yet), and report the error above.
   This ships first and alone: the sooner builds read `format` entries, the
   fewer builds depend on rule 6.
2. **Write `format` entries.** Compute a conversation's requirements when it is
   written.
   This arrives with the first RFD that names a requirement.

## References

- [RFD 011]: System notifications, which add fields to existing entries.
- [RFD 065]: Attached resources on chat requests.
- [RFD 066]: The blob store.
- [RFD 097]: Stable identifiers for every stream entry.
- [RFD 143]: Content blocks in tool call responses.
- `crates/jp_conversation/src/stream/entry.rs`: how unknown entries are
  preserved.
- `crates/jp_conversation/src/patch.rs`: overlays, which fail the load on an
  unknown matcher or action.
- `crates/jp_conversation/src/compat.rs`: recovery of stored configuration.

[RFD 011]: 011-system-notification-queue.md
[RFD 065]: 065-typed-resource-model-for-attachments.md
[RFD 066]: 066-content-addressable-blob-store.md
[RFD 097]: 097-stable-event-identifiers.md
[RFD 143]: 143-content-blocks-in-the-conversation-stream.md
