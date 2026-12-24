# Record MCP tool definitions with the conversation

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-19
- **Label**: domain=conversation
- **Label**: domain=llm
- **Label**: domain=mcp
- **Label**: package=jp_conversation
- **Label**: relevant-rfd=105
- **Label**: relevant-rfd=152
- **Label**: type=pre-rfd

RFD 152 sends a tool's definition in the message that offers the tool, and JP
resolves that definition again for its position on every request (RFD 105).
An MCP tool's definition comes from its server's current listing, or from a
config file that overrides it.

When the server changes a definition, JP resolves the new text for the earlier
position too.
That changes a message JP already sent: the reasoning produced after that
message is dropped once, and the model reads the new definition as if it had
always been there.

A server that JP no longer starts has the same effect.
Disabling the last enabled tool of a server stops JP from starting it, and JP
starts no server to resolve an earlier position (RFD 105).
The tools of that server then drop out of the earlier messages that offered
them.

**Starts**: after RFD 152 phase 4 (T-1zgv8ks).
It adds to the stored conversation, so it needs an RFD first.

## Idea

Record what the server reported for a tool in the conversation when the tool is
first offered, for example in the config delta that enables it, and resolve the
definition for a position from that record.

- A later listing that differs is then a change at the position where JP saw it:
  RFD 105 derives it as a changed definition, and a provider appends it.
- A conversation whose server is unreachable still builds the requests it sent
  before.

## To settle

- [ ] Where the record lives: a config delta, or a stream entry of its own, and
      how an older version of `jp` treats it (RFD 144)
- [ ] What is recorded: the definition, or a digest of it, which detects a
      change and cannot reproduce the earlier text
- [ ] Whether a built-in tool is recorded too: its definition changes with a JP
      release in the same way

W-0syy232#tools-defined-in-a-message holds the requests that show a definition
has to be sent again exactly as it was first sent.
