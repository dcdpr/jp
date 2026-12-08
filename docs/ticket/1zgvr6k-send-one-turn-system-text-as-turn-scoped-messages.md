# Send one-turn system text as turn-scoped messages

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: relevant-rfd=011
- **Label**: type=enhancement

Anthropic accepts a `role: system` message with `clear_at: "next_user_message"`
(beta header `mid-conversation-system-clear-at-2026-08-21`).
The model reads it until the next user message, tool results included.
After that it stays in the request, renders nothing, and costs no input tokens.

A cleared message has to be sent again verbatim on every later request: removing
or rewording it changes an earlier message, which costs the reasoning after it
on Claude models with preserved thinking.
JP would therefore have to store each one.

It fits text meant for one turn:

- The notifications of RFD 011.
- The instruction JP adds when a tool call is forced on a model that rejects a
  forced `tool_choice`.

Config changes persist, so RFD D31 has no use for it.
