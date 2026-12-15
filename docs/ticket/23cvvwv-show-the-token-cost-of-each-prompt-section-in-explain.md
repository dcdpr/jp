# Show the token cost of each prompt section in --explain

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-15
- **Label**: client=cli
- **Label**: domain=llm
- **Label**: package=jp_cli
- **Label**: relevant-rfd=085
- **Label**: type=enhancement
- **Parent**: T-23cvdnh

RFD 085's `--explain` prints the system prompt sections, tool schemas, and
attachments a request carries.
It doesn't say what each costs.

Every instruction and tool a user adds to their config is sent with every later
request.
With no cost per part, nothing prompts removing one (W-0r53c6k).

Add a token count to each entry of `system.sections`, `tools`, and `attachments`
in the explain output, and a total.

To decide while implementing:

- **The counter.** A provider's own count is exact and costs a request (D70
  proposes `Provider::count_input_tokens`).
  A local estimate is free and off by a margin that depends on the model.
  `--explain` makes no provider call.
- **The schema.** Whether the counts are fields of the v1 output or wait for a
  v2.

Waits on RFD 085.
