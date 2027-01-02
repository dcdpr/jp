# Bind a review to a conversation when it starts

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-11-27
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=136
- **Label**: type=feature

A review is bound to a conversation by its first pass: a new one, or the one `jp
review submit --id` names.
The browser UI's Send names none.
A review of files the assistant just wrote is therefore answered by a new
conversation that knows nothing of how they were written, unless the first pass
is sent from the terminal.

The flow this ticket makes work:

1. In the conversation that wrote the files: `jp query --cfg skill/review "Start
   a review of the RFD."`
2. The assistant calls `review_start`, and answers with the review's address.
3. The reviewer comments in the browser, and Send runs each pass in that
   conversation: same model, same history, with the review instructions and
   tools the skill added.
4. In the terminal, `jp conversation print` shows the drafting turns and the
   passes as one conversation, and `jp query` continues it.

## Changes

All in `crates/plugins/command/review`; the host and the plugin protocol stay as
they are.
A tool call already carries its conversation (`ToolCall::conversation`), the
workspace root, and its access policy.

- **Binding at creation.** `cmd::create` takes an optional conversation and sets
  `Passes::conversation`.
  A review bound before its first pass needs nothing more:
  `Passes::conversation_for` runs the first pass there, `Passes::carry` sends
  the files whole, and `Passes::admits` accepts tool calls from it.
- **`jp review start --id CONVERSATION`**, as `submit --id` takes it.
- **`review_start`**, a third tool, described below.
- **The skill.** `config/review.toml` enables `review_start`, and tells the
  assistant to start a review when asked for one, give the reviewer its address,
  and end the turn: the reviewer's first pass continues it.
- **The browser UI** shows the review's conversation in the header; `GET
  /api/reviews/{id}` already returns it.
  A review started in the browser stays unbound, so its first pass starts a new
  conversation.
- **[RFD 136]**, edited in place: "Conversation binding", the tools, and the CLI
  table.

## `review_start`

`source = "plugin.command.review.start"`, off unless the skill enables it, as
the other two are.

| Parameter | Type             | Meaning                                                |
| --------- | ---------------- | ------------------------------------------------------ |
| `files`   | array of strings | Files to review, relative to the workspace root.       |
| `title`   | string, optional | Review title; defaults to the file names when omitted. |

- It starts the review as `jp review start` does, with the reviewer as its
  author and the `base` option applied, bound to the call's conversation.
  A call with no conversation behind it is refused.
- It checks the call's access policy: read on each file, and create on the store
  when the store is inside the workspace.
- It answers with the review's id and its address on the running server
  (`Store::server`), or with the command that starts a server when none runs.
- It opens no browser: the turn may have been asked for from another device.

## Notes

- The first pass sends the files whole and numbered, though the conversation
  wrote them.
  Comments are placed by line in a recorded version, and what the conversation
  holds of the files may be older.

- A pass runs every tool its conversation has enabled, without asking ([RFD
  136], Drawbacks).
  Bound to a working conversation, that is the whole tool set of its persona;
  T-1hetcnt is the way out.

- The server reads review files from the review's own checkout (T-1sndsgh), and
  starts passes only for the server's checkout until T-2agkffj.

- A pass that ran without the review tools looks like one that answered in
  prose; T-1sndsgg reports it.

- [x] Bind a review to a conversation at creation, and add `jp review start
      --id`

- [x] Add `review_start`: its definition, handler, and access checks, with the
      address in its answer

- [x] Enable it in `config/review.toml`, with what to do when asked for a review

- [x] Show the review's conversation in the browser UI's header

- [x] Describe the binding, the tool, and `start --id` in [RFD 136]

- [x] Regenerate this workspace's definitions (`.jp/mcp/tools/review`), and
      carry the skill's changes into `.jp/config/skill/review.toml`, whose
      `extends` gains `start.toml`

[RFD 136]: ../rfd/136-review-engine-for-workspace-files.md
