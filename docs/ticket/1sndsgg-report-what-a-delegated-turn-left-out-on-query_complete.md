# Report what a delegated turn left out on query_complete

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-27
- **Label**: client=cli
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: package=jp_cli
- **Label**: package=jp_plugin
- **Label**: type=feature

A delegated turn omits tools from command plugins that fail admission and from
MCP servers that fail to start, without reporting those omissions to the plugin
that requested the turn.
The turn runs without those tools and finishes with `outcome = "finished"`.
Identified by reading the code; not yet reproduced.

## What happens

`prepare_turn` (`crates/jp_cli/src/cmd/plugin/dispatch.rs`) runs the turn with
`Printer::sink()` and `interactive = false`.

- `TurnInputs::collect` (`cmd/query/turn_start.rs`) admits the turn's command
  plugins with `admit_turn_plugins`.
  Without a terminal, a binary that needs approval is refused (`not_approved` in
  `cmd/plugin/admission.rs`), and `report_refused_plugins` prints the reason to
  the turn's printer, the sink.
  The refusal is also a `warn!` in the host's log.
- `TurnInputs::run` reports MCP servers that didn't start with
  `report_skipped_servers`, to the same printer.

`jp-review` is where it shows: a pass on a conversation whose config leaves
`jp-review` needing approval runs without `review_reply` and `review_comment`.
The assistant edits the files and answers in prose, every comment stays open,
and the pass is recorded `completed`.
A rebuilt `jp-review` gets there on its own, since an approval is pinned to the
binary's checksum.

## Proposal

Add `unavailable` to `QueryCompleteResponse`: one entry per refused plugin or
skipped MCP server, carrying its name, the refusal or failure reason, and the
omitted tool names.
The field is omitted when all configured plugins and servers are available, and
on older hosts.
Introduce a new protocol version so plugins that depend on this field can
require it.

`jp-review` records it on the pass's `Ended` record and shows it beside the
outcome.

The turn still runs.
Refusing it before it starts needs the request to name the tools it can't do
without, as `refuse_forced_tool` does for `--tool`; add that if passes that ran
without their tools turn out to be common.

- [ ] Collect refused plugins and skipped MCP servers from the turn, in place of
      only printing them
- [ ] Send them as `unavailable` on `query_complete`, and add the protocol
      version to the table in `jp_plugin::protocol`
- [ ] Test through `run_plugin`: a turn with a refused plugin reports it, and
      one with nothing left out omits the field
- [ ] `jp-review`: record it on the pass, and show it in `jp review show` and
      the browser UI
- [ ] Note the field in RFD 072's description of `query_complete`
