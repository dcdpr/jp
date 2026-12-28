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

A provider route can accept less than JP is about to send it.
Today a route can declare one such limit: `QueryStream::tool_response_ceiling`
(RFD 115), which the MCP Host uses to truncate a tool response.
Every other limit is handled inside the provider that has it, with a policy the
user cannot see or change.

RFD 155 measured four limits on the Antigravity ACP route (`agy` 1.6.4):

| Limit                    | Measured                                            | What RFD 155 does inside the provider                                  |
| ------------------------ | --------------------------------------------------- | ---------------------------------------------------------------------- |
| Tool declarations        | 60,000 bytes of name, description, and input schema | Declares the smallest tools, routes the others through `call_mcp_tool` |
| Tool response            | 49,152 bytes                                        | Declares a `tool_response_ceiling`                                     |
| Text of one user message | 192,000 bytes                                       | Sends the prompt in parts                                              |
| Appended system prompt   | No limit up to 1.5 MB                               | Nothing                                                                |

Other routes have limits of the same kind: a context window, a maximum number of
tools, a maximum schema depth, a maximum size per attachment.

The proposal is that a route declares its limits as data, and JP decides what to
do when a request exceeds one, by a policy the user configures: fail the query,
warn and trim, or apply a strategy that fits the limit.

## Questions for an RFD

- **Which limits.** A fixed set (tool declarations, system prompt, prompt text,
  tool response, attachment size) or an open one.
  Whether a limit is in bytes, in tokens, or in a count, and who converts.
- **Where a route declares them.** `tool_response_ceiling` belongs to the route
  and not to the model, because a credential chain can move a Turn to another
  route between requests.
  Limits that are known before the request (tool declarations, system prompt)
  cannot come back on `QueryStream`, which exists only after the request
  started.
- **What the policies are.** `error` and `warn and trim` apply to any limit.
  Trimming a tool list needs an order (which tools go first), and trimming a
  system prompt needs to know which sections are optional.
  A route may also offer a strategy of its own, as RFD 155 does for tools over
  the budget; decide whether such a strategy is a policy value or stays private
  to the provider.
- **Where the user configures it.** Per provider, per model, or per
  conversation, and what the default is.
  A default of `error` changes behavior for routes that silently truncate today.
- **Relation to existing work.** RFD 115 (`size_threshold` and provider
  ceilings), RFD 108 (discoverable tools, which shrink a tool list by design),
  T-0n0pex2 (the query path never fits a conversation to the context window),
  and T-1z1jbg9 (the combined size of a cycle's tool responses) each cover one
  limit.
  Decide whether this generalizes them or sits beside them.
