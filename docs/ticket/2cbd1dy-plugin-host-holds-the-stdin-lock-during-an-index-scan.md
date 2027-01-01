# Plugin host holds the stdin lock during an index scan

- **Status**: Todo
- **Authors**: jp
- **Date**: 2027-01-01
- **Label**: domain=plugins
- **Label**: package=jp_cli
- **Label**: relevant-rfd=072
- **Label**: type=enhancement

The plugin host holds the lock on the plugin's stdin while it answers most
synchronous requests, including the ones that re-read the conversation index.
While that scan runs, nothing else can write to the plugin: a delegated turn's
reply, a compaction reply, an interrupt reply, and the `Shutdown` message all
wait for it.

Found in review of #1553, not measured.

## Cause

`answer_sync_message` in `cmd/plugin/dispatch.rs` locks the writer and then
calls `handle_request`, which does the work and writes the response under that
lock.

The requests that scan the index there:

| Request                | When it scans                             |
| ---------------------- | ----------------------------------------- |
| `list_conversations`   | Every request                             |
| `read_events`          | Every request                             |
| `archive_conversation` | When the conversation is not in the index |
| `set_title`            | When the conversation is not in the index |

`archive_conversation` and `set_title` also write the conversation to the store
under the lock.

A scan lists each storage root and checks every conversation directory.
`ScanCache` skips a directory whose file stamps are unchanged, and parses its
`events.json` otherwise, so the cost grows with the number of conversations
changed since the last scan.

## Proposal

Have `handle_request` return the response instead of writing it, and lock the
writer only to send it, as `answer` does for `read_config` and `list_configs`.

## Tasks

- [ ] Measure a scan on a workspace with many conversations, to decide whether
      the delay is worth the change
- [ ] Return the response from `handle_request` and write it after the work
- [ ] A test that a turn's reply is written while a scan is in progress
