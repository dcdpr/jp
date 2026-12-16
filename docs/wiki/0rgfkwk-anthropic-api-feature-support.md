# Anthropic API Feature Support

- **Status**: Reference
- **Authors**: jp
- **Date**: 2026-12-16
- **Parent**: W-00fjx0a
- **Label**: domain=llm
- **Summary**: Which features of Anthropic's Messages API JP's Anthropic
  provider uses, which it does not, and the ticket or RFD tracking each gap.

Anthropic's Messages API has many optional features beyond sending messages.
This page lists the ones relevant to JP, with whether
`crates/jp_llm/src/provider/anthropic.rs` uses each, and what tracks the
features it does not use.
A checked item is used; an unchecked one is not.

The subscription route sends requests through Claude Code over ACP, so it uses
only what Claude Code exposes; this page describes the API route.

## Output and schemas

- [x] [JSON outputs][structured-outputs]: the answer constrained to a JSON
      schema, sent as `output_config.format`.
      See W-00dxyb7.
- [ ] [Strict tool use][strict-tool-use]: `strict: true` on a tool definition.
      Anthropic limits each request to 20 strict tools, 24 optional parameters,
      and 16 union-typed parameters across all strict schemas, which a large
      tool catalogue exceeds.
      Worth revisiting once RFD 108 keeps most tools out of each request.
- [ ] [Tool input examples][input-examples]: `input_examples` on a tool
      definition, example argument objects shown to Claude beside the schema.
      Each example must be valid against the tool's `input_schema`.
      JP's `conversation.tools.<name>.examples` is free text served by
      `describe_tools`, not this field.

## Tool catalogue

- [ ] [Deferred tools and tool search][tool-search]: `defer_loading: true` keeps
      a tool's definition out of the prompt until a search returns it.
      RFD 108 designs a JP-side equivalent that works on every provider.
- [ ] [Mid-conversation tool changes][midconv]: `tool_addition` and
      `tool_removal` blocks, which change the offered tools without invalidating
      the prompt cache.
      Designed in RFD D71.
- [ ] [Programmatic tool calling][programmatic]: `allowed_callers`, letting code
      running in Anthropic's code execution sandbox call a tool.
- [ ] [Fine-grained tool streaming][fine-grained]: `eager_input_streaming`.

## System prompt and context

- [x] [Prompt caching][prompt-caching]: `cache_control` breakpoints on tools,
      the system prompt, and messages.
- [ ] [Mid-conversation system messages][midconv]: `role: system` messages
      appended after the cached prefix.
      Designed in RFD D71.
- [ ] [Turn-scoped system messages][midconv-clear]: `clear_at` on a system
      message.
- [ ] [Context editing][context-editing]: `context_management` strategies.
      JP builds the request field, but gates it on a beta header name Anthropic
      does not use (T-1zns5zf).

## Request options

- [x] [Fast mode][fast-mode]: `speed: "fast"`, with its beta header added
      automatically.

[context-editing]: https://platform.claude.com/docs/en/build-with-claude/context-editing
[fast-mode]: https://platform.claude.com/docs/en/build-with-claude/fast-mode
[fine-grained]: https://platform.claude.com/docs/en/agents-and-tools/tool-use/fine-grained-tool-streaming
[input-examples]: https://platform.claude.com/docs/en/agents-and-tools/tool-use/define-tools#providing-tool-use-examples
[midconv]: https://platform.claude.com/docs/en/build-with-claude/mid-conversation-system-messages
[midconv-clear]: https://platform.claude.com/docs/en/build-with-claude/mid-conversation-system-messages#turn-scoped-system-messages
[programmatic]: https://platform.claude.com/docs/en/agents-and-tools/tool-use/programmatic-tool-calling
[prompt-caching]: https://platform.claude.com/docs/en/build-with-claude/prompt-caching
[strict-tool-use]: https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use
[structured-outputs]: https://platform.claude.com/docs/en/build-with-claude/structured-outputs
[tool-search]: https://platform.claude.com/docs/en/agents-and-tools/tool-use/tool-search-tool
