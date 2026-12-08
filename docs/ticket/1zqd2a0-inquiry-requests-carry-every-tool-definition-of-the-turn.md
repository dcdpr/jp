# Inquiry requests carry every tool definition of the turn

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=llm
- **Label**: package=jp_cli
- **Label**: type=enhancement

`LlmInquiryBackend` sends the turn's full tool list with every inquiry, under
`tool_choice: none` (`crates/jp_cli/src/cmd/query/tool/inquiry.rs`).
Two reasons are behind that:

- **Prompt cache.** The request prefix matches the main turn's, so an inquiry on
  the assistant's own model reuses its cache.
  Anthropic caches per model, so an inquiry on a dedicated model
  (`conversation.inquiry.assistant.model`) gains nothing from it.
- **Request validity.** The replayed history holds tool-use blocks, which some
  providers may reject when the request defines no tools.
  This hasn't been checked against each provider.

With many MCP tools configured, every inquiry on a dedicated model pays for the
full tool schema set (167 tools in the trace that surfaced this) and gets no
cache in return.

## To decide

- Which providers reject a request whose history has tool calls but which
  defines no tools, and what they need instead (only the tools the history
  names, or the history's tool calls rewritten as text).
- Whether to send the full list only when the inquiry model is the assistant's,
  where the cache pays for it, and the minimum otherwise.
