# Add a signal-cli wrapper that passes only served chats

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-02
- **Label**: domain=plugins
- **Label**: type=feature

T-1wbqg4w makes the chat bridge drop messages from chats it does not serve.
Any other program that reads the same Signal account through `signal-cli` needs
the same check, and today would write it again: which notifications carry a
chat, how a group is told from a direct chat, which identifiers name a sender,
and where attachments are saved.
Signal delivers every message to each of an account's linked devices, so that
check is all that keeps one program's chats away from another, and every copy of
it is a place to get it wrong.

`signal-filter` wraps `signal-cli` and applies the check for whatever program
starts it:

```sh
signal-filter --group Z3JvdXA= --direct 11111111-1111-4111-8111-111111111111 -- \
    signal-cli -a +31600000000 jsonRpc
```

The program speaks `signal-cli-jsonrpc(5)` on the wrapper's stdin and stdout, as
it would to `signal-cli jsonRpc` itself.

Depends on T-1wbqg4w.

## Design

- **A wrapper, one per program.** It runs the command after `--` as a child
  process and relays lines between that child and its own stdin and stdout.
  There is no socket and no shared daemon: each linked device receives every
  chat, so each machine filters for itself either way.
- **Served chats.** `--group <ID>` and `--direct <ACCOUNT>` (a number or an
  account UUID), each repeatable, name the served chats.
  With neither, it refuses to start.
  A direct chat is served when any of the sender's identifiers is listed.
- **Inbound fails closed.** It passes two kinds of line from `signal-cli`: a
  JSON-RPC response, and a `receive` notification whose envelope holds a
  `dataMessage` from a served chat, in either form `signal.rs` reads today
  (`params.envelope` and `params.result.envelope`).
  Every other line is dropped: receipts, typing notices, sync messages, lines
  that are not JSON, and any kind it does not know.
  Every response belongs to a request the wrapper forwarded, since no other
  request reaches `signal-cli`.
- **Outbound fails closed.** It forwards a request only when the method is one
  it knows (`send` and `sendTyping` to start with), every parameter name is one
  it knows for that method, and every target is a served chat.
  Listing the parameters it accepts, not the ones it refuses, is what makes this
  hold: `send` also takes `username` and `noteToSelf` as targets, and
  `signal-cli-jsonrpc(5)` accepts a multi-value parameter under a singular and a
  plural name.
  A refused request never reaches `signal-cli`, and is answered with a JSON-RPC
  error carrying its `id`.
- **Attachments.** It removes the saved files of a dropped message, as the
  bridge does.
  `--attachments-dir <PATH>` names the directory when it is not `signal-cli`'s
  default.
  A program that needs no attachments passes `--ignore-attachments` to
  `signal-cli` in the wrapped command.
- **What it writes.** On its own stderr: that a message from an unserved chat
  was dropped and whether that chat was a group or direct, and that a request
  was refused, with its method.
  Never a chat ID, sender, name, text, attachment name, or parameter value.
  Other dropped lines are not reported.
- **Lifetime.** It exits with the child's status when the child exits.
  When its stdin closes or it is signalled, it stops the child and waits for it.
- **One implementation.** A `crates/contrib/signal-filter` crate holds a library
  and the binary.
  The library is pure: the served set, the inbound verdict (the module T-1wbqg4w
  adds, moved here), the request check, and the attachment path rules
  (`default_attachments_dir` and `is_file_name` in `signal.rs`).
  The bridge's Signal reader calls the library, so the bridge and the wrapper
  cannot disagree about which chats pass.
  The binary's argument parsing sits behind a `cli` feature the bridge leaves
  off, as `comfort`'s does.
- **Not named `jp-*`.** `jp` lists every `jp-*` executable on `$PATH` as a
  plugin (`plugin_name` in `jp_cli`'s `discovery.rs`), and this is not one: its
  stdin and stdout carry `signal-cli`'s protocol, not the plugin protocol.

## Known limits

- It guards against mistakes, not against a hostile program: anything running as
  the same user can start `signal-cli` without it.
- Each machine lists its own chats.
  Nothing checks across machines that a chat is served by one program only.
- It does not read the wrapped command's flags.
  `--send-read-receipts` there still marks messages in unserved chats as read.
- One account per process.
  A request in `signal-cli`'s multi-account mode carries an `account` parameter,
  which is refused as unknown.

## Tasks

- [x] The library: served set, inbound verdict, request check, attachment path
      rules
- [x] The bridge's Signal reader uses the library, with no change in behavior
- [x] The binary: flags, the child process, both relays, exit and shutdown
- [x] Decide what happens to the child's stderr: `signal-cli` can name a sender
      there at its default verbosity, which T-1wbqg4w handles by passing
      `--scrub-log`; the wrapper does not read the wrapped command's flags
      (decided: passed through unchanged, and the README's usage runs
      `signal-cli --scrub-log`; dropping it would hide why `signal-cli` failed)
- [x] Tests on recorded JSON-RPC lines: a `dataMessage` from a served group and
      from a served direct chat (by number and by account UUID) passes, in both
      notification forms; one from an unserved chat, a receipt, a typing notice,
      a sync message, an unknown notification, and a line that is not JSON are
      dropped; a response passes; a `send` to a served chat is forwarded; a
      `send` to an unserved chat, one with an unknown parameter, one naming
      `username` or `noteToSelf`, an unknown method, and a line that is not one
      JSON object are refused; a dropped message's attachments are removed; no
      stderr line holds a chat ID, sender, or text; starting with no served chat
      fails
- [x] README: usage, the two fail-closed rules, and the limits
