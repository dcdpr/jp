# Plugin host holds the stdin lock during an index scan

- **Status**: Todo
- **Authors**: jp
- **Date**: 2027-01-01
- **Label**: domain=plugins
- **Label**: package=jp_cli
- **Label**: relevant-rfd=072
- **Label**: type=enhancement

The plugin host holds the plugin stdin lock while answering most synchronous
requests, including requests that reload the conversation index.
While an index scan runs, no other task can write to the plugin.
Delegated turn replies, compaction replies, interrupt replies, and the
`Shutdown` message all wait for the lock.

Found in review of #1553, not measured.

## Cause

`answer_sync_message` in `cmd/plugin/dispatch.rs` locks the writer and then
calls `handle_request`, which does the work and writes the response under that
lock.

These requests can trigger an index scan while holding the lock:

| Request                | When it scans                             |
| ---------------------- | ----------------------------------------- |
| `list_conversations`   | Every request                             |
| `read_events`          | Every request                             |
| `archive_conversation` | When the conversation is not in the index |
| `set_title`            | When the conversation is not in the index |

`archive_conversation` and `set_title` also write the conversation to storage
under the lock.

A scan lists each storage root and checks every conversation directory.
`ScanCache` skips directories whose file stamps are unchanged and parses
`events.json` otherwise, so the cost grows with the number of conversations
changed since the last scan.

## Proposal

Return the response from `handle_request` instead of writing it directly, and
acquire the writer lock only while writing the response, as `answer` does for
`read_config` and `list_configs`.

## Tasks

- [ ] Measure a scan on a workspace with many conversations to decide whether
      the delay is worth the change
- [ ] Return the response from `handle_request` and acquire the writer lock only
      to write the response
- [ ] Add a test verifying that a turn reply is written while an index scan is
      in progress
