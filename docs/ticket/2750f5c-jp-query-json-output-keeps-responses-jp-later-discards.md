# jp query JSON output keeps responses JP later discards

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-22
- **Label**: client=cli
- **Label**: domain=conversation
- **Label**: package=jp_cli
- **Label**: type=bug

`jp query --format json` writes each assistant response to stdout as soon as it
is complete.
When JP later discards that response, the record stays on stdout and nothing on
stdout marks it as discarded, so a script cannot tell which records to keep.

`TurnCoordinator::push_event` emits the record, and
`TurnCoordinator::discard_response` removes the event from the conversation only
(both in `crates/jp_cli/src/cmd/query/turn/coordinator.rs`).
Two cases call `discard_response`:

- **Refusal:** the provider ends the stream with `FinishReason::Refused` after a
  message or reasoning block was completed.
- **Unusable response:** the provider rejects its own response
  (`StreamErrorKind::UnusableResponse`), and JP resends the request.
  The command can then exit 0 with records from both attempts on stdout.
  JP prints a notice, but on stderr.

For an unusable response, a discarded *message* only occurs when strict tools
are enabled, which requires opting in via the `structured-outputs-2025-10-27`
beta header.
With an output schema, only reasoning records can be left over.
If strict tools become the default, this becomes much easier to hit.

## Options

- Emit a record on stdout that says which earlier records to discard.
  This requires a new output contract, and emitted records carry no event ID for
  a discard record to reference.
  RFD D34 (Versioned Machine Output Envelope) is the place to define it.
- Hold response records until the response is accepted.
  This delays the output of every provider.

## Related

T-0eyhhgp covers the exit status of a refusal, and the same mismatch between the
terminal and the saved conversation.

Raised in review on PR #1519 (comment 5024361386).
