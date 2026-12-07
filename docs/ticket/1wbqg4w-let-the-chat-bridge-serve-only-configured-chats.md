# Let the chat bridge serve only configured chats

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-02
- **Label**: domain=plugins
- **Label**: type=enhancement

`jp serve chat` decides whom to answer by sender alone: `Bridge::receive` looks
the sender up in `people`, and the chat a message arrived in plays no part.
A configured person writing in any group the account belongs to starts a turn
there.
The group's recent lines go to `decide.url`, context lookups run, and the answer
is posted back to that group.
An unconfigured member of such a group is logged with their identifiers and
printed once with their name.

Signal delivers every message to each of an account's linked devices, so this
matters most when the bridge shares its account with another program: the bridge
receives, and can act on, chats it was never meant to serve.

## Design

A `chats` option names the chats the bridge serves:

```toml
[plugins.command.serve-chat.options.chats.team]
group = "Z3JvdXA="      # a group ID, from `signal-cli listGroups`

[plugins.command.serve-chat.options.chats.maintainer]
direct = "maintainer"   # a key in `people`
```

- **Required.** `chats` must hold at least one entry, as `people` must.
  An optional allowlist fails open: leaving it out would serve every chat.
  Existing configurations stop starting until they list their chats, and the
  error says how.
- **One target per entry.** Each entry sets exactly one of `group` and `direct`.
  `direct` names a `people` key that has a `signal` identifier.
  Two entries naming the same target are rejected.
- **Decided in the transport.** The Signal reader (`read_messages` in
  `signal.rs`) decides from the `receive` notification whether its chat is
  served, before it builds an `Inbound`.
  Nothing downstream of the transport (the sender lookup, the unknown-sender
  notice, the recent-lines buffer, `decide`, `inject`, the queue) sees a message
  from an unserved chat.
  A direct chat matches on any of the sender's identifiers, as
  `Options::signal_person` does.
- **A pure verdict.** Whether a chat is served is a function of the notification
  and the served set: the group IDs and account identifiers that `chats` and
  `people` resolve to when the options are read.
  It lives in a module that uses no bridge, host, or options types, tested on
  recorded JSON-RPC lines, so T-1wbs6sw can move it into a crate of its own
  unchanged.
- **What is logged.** A dropped message logs that it was dropped and whether its
  chat was a group or direct.
  It never logs the chat ID, sender, name, text, or attachment names.
  A direct chat's ID is the sender's account, and an unkeyed hash of a phone
  number can be reversed by trying every number, so no hash is logged either.
- **Attachments.** `signal-cli` downloads the attachments of every chat.
  The reader removes the files of a dropped message, resolving their paths as
  `attachments` in `signal.rs` does.
  A `signal.ignore_attachments` option (default `false`) passes
  `--ignore-attachments` for a bridge that needs no attachments at all; an
  attachment then reaches the turn as one the bridge couldn't save.
- **Outbound is unchanged.** Alerts still go to `admin`, whether or not that
  direct chat is served.
- **A scrubbed `signal-cli` log.** `signal-cli` runs with `--scrub-log`.
  At its default verbosity it logs at INFO to stderr, and at least one line
  names a sender ("Ignoring a group message from an unauthorized sender"); the
  flag masks phone numbers, account UUIDs, and group IDs in every line.

An unconfigured sender in a served chat is handled as today.

## Known limits

- `signal-cli` sends read receipts for every chat (`--send-read-receipts`
  applies to the whole process), so a message in an unserved chat is still
  marked read.
- The check guards the bridge, not `signal-cli`, which still receives and
  decrypts every chat's messages on the bridge's machine.

## Tasks

- [x] `chats` in `Options`, with validation and the startup error
- [x] The verdict and the reader's drop path, with attachment removal
- [x] `signal.ignore_attachments`
- [x] Check what `signal-cli` writes to stderr when a message arrives: the
      bridge forwards each line at INFO, and must not forward one that names a
      sender or a chat (it can; `--scrub-log` masks them)
- [x] Check that an attachment's file is complete when its notification arrives
      (it is: `AttachmentStore` writes a temporary file and moves it into place
      before the receive handler emits the notification)
- [x] Tests: a message in an unserved group or direct chat produces no `Inbound`
      and no log field holding its text, sender, chat ID, or attachment name; a
      served direct chat matches by account UUID and by number; a dropped
      message's attachments are removed; `Options::read` rejects a missing or
      empty `chats`, an entry with both or neither target, and a `direct` naming
      no one in `people`
- [x] README, `HELP_TEXT`, and the `options` module docs
