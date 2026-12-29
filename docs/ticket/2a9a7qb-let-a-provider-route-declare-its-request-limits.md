# Let a provider route declare its request limits

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-28
- **Label**: domain=llm
- **Label**: package=jp_cli
- **Label**: package=jp_config
- **Label**: package=jp_llm
- **Label**: relevant-rfd=115
- **Label**: relevant-rfd=155
- **Label**: type=pre-rfd

A provider route can impose tighter limits on a request than JP expects to send.
Routes can only declare one limit so far: `QueryStream::tool_response_ceiling`
(RFD 115), which the MCP Host uses to truncate tool responses.
Every other limit is handled inside the provider with a hardcoded policy the
user cannot inspect or change.

Qualification for RFD 155 measured four limits on the Antigravity ACP route
(`agy` 1.6.4):

| Limit                    | Measured                                            | Provider behavior in RFD 155                                           |
| ------------------------ | --------------------------------------------------- | ---------------------------------------------------------------------- |
| Tool declarations        | 60,000 bytes of name, description, and input schema | Declares the smallest tools, routes the others through `call_mcp_tool` |
| Tool response            | 49,152 bytes                                        | Declares a `tool_response_ceiling`                                     |
| Single user message text | 192,000 bytes                                       | Splits the prompt into parts                                           |
| Appended system prompt   | No limit up to 1.5 MB                               | Nothing                                                                |

Other routes have limits of the same kind: a context window, a maximum number of
tools, a maximum schema depth, and a maximum size per attachment.

Instead, each route should declare its limits as data so JP can apply a
user-configured policy when a request exceeds a limit: fail the query, warn and
trim, or apply a route-specific fallback.

## Questions for an RFD

- **Which limits.** Decide whether limits form a fixed set (tool declarations,
  system prompt, prompt text, tool response, attachment size) or an open one,
  and whether each limit is expressed in bytes, tokens, or counts (and which
  layer converts between them).
- **Where a route declares them.** `tool_response_ceiling` belongs to the route
  rather than the model, because a credential chain can move a Turn to another
  route between requests.
  Limits checked before sending a request (tool declarations, system prompt)
  cannot be returned on `QueryStream`, which exists only after the request
  starts.
- **What the policies are.** `error` and `warn and trim` apply to any limit.
  Trimming a tool list needs an order (which tools go first), and trimming a
  system prompt needs to know which sections are optional.
  A route may also offer a strategy of its own, as RFD 155 does for tools
  exceeding the declaration budget; decide whether that strategy is a policy
  value or stays private to the provider.
- **Where the user configures it.** Decide whether policies are configured per
  provider, per model, or per conversation, and what the default should be.
  Defaulting to `error` changes behavior for routes that silently truncate.
- **Relation to existing work.** RFD 115 (`size_threshold` and provider
  ceilings), RFD 108 (discoverable tools, which shrink a tool list by design),
  T-0n0pex2 (the query path never fits a conversation to the context window),
  and T-1z1jbg9 (the combined size of a cycle's tool responses) each cover one
  limit.
  Decide whether this generalizes them or lives alongside them.
