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
It does not report the token cost of each part.

Every instruction and tool in the config is sent with every request.
Without per-section token counts, users have no visibility into what to trim
(W-0r53c6k).

Add a token count to each entry in `system.sections`, `tools`, and `attachments`
in the `--explain` output, along with a total.

To decide while implementing:

- **The estimator.** The counts are local estimates, labelled as estimates in
  both text and JSON output, since `--explain` makes no provider call.
  A provider-side count (RFD D70's `Provider::count_input_tokens`) only
  estimates a whole request, would require one request per section, and would
  break the no-network guarantee; any provider-side count belongs in a separate
  opt-in design.
- **The schema.** Whether the token counts are added to the v1 schema or
  deferred to v2.

Blocked on RFD 085.
