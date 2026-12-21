# A forced tool call rewrites the ACP system prompt

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-21
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=110
- **Label**: relevant-rfd=152
- **Label**: type=bug

On the Anthropic subscription route Claude Code accepts no `tool_choice`.
When `assistant.tool_choice` forces a tool, `PreparedRequest::new`
(`acp/transcript.rs`) appends the instruction (`forced_tool_nudge`) to the
system prompt of that one request.
The system prompt then differs from the one every earlier request sent, and goes
back to it on the next request.

Read from the code on 2026-12-21, not run:

- The forced request reads nothing from the prompt cache.
- On a model with preserved thinking, the earlier reasoning no longer matches
  that request, and the reasoning of the forced answer no longer matches the
  requests after it.

T-1zha805 fixes the same case on the API route: it sends the instruction as the
last system message of the request, and records the answer's reasoning without
its signature.
`jp query -u` does not reach the provider today (T-1z1pqeb), so only a tool
forced through config triggers this.

**Starts**: after T-1va4c21 writes transcript records for system text, which is
the form the instruction takes on this route.

- [ ] Measure a forced tool call on Fable 5.2 with thinking: the cache read of
      the forced request, and what the API drops on it and on the next turn
- [ ] Send the instruction as a transcript record after the prompt, and leave
      the system prompt as it is
- [ ] Record the reasoning of the forced answer without its signature, where JP
      turns ACP events into stored events (T-250xxaf)
