# signal-filter

Wraps `signal-cli` in JSON-RPC mode, forwarding only the chats a program is
configured to serve.

Signal delivers every message to each device linked to an account, so a program
reading `signal-cli` receives every chat the account belongs to.
When multiple programs share one account, each must ignore chats belonging to
the others.
`signal-filter` enforces that boundary for programs that do not filter chats
themselves: it runs the command after `--`, inspects every JSON-RPC line in both
directions, and forwards only traffic for the served chats.

```sh
signal-filter --group Z3JvdXA= --direct 11111111-1111-4111-8111-111111111111 -- \
    signal-cli --scrub-log -a +31600000000 jsonRpc --ignore-attachments
```

The parent program speaks `signal-cli-jsonrpc(5)` over `signal-filter`'s stdin
and stdout, just as it would to `signal-cli jsonRpc` directly.
`jp serve chat` applies the same checks in-process through this crate's library.

## Options

| Option                    | Meaning                                                       |
| ------------------------- | ------------------------------------------------------------- |
| `--group <ID>`            | Serve the group chat with this group ID. Repeatable.          |
| `--direct <ACCOUNT>`      | Serve the direct chat with this phone number or account UUID. |
|                           | Repeatable.                                                   |
| `--attachments-dir <DIR>` | Directory where the command saves attachments. Defaults to    |
|                           | `$XDG_DATA_HOME/signal-cli/attachments` (or                   |
|                           | `$HOME/.local/share/signal-cli/attachments`).                 |

At least one `--group` or `--direct` flag is required.
Find a group's ID with `signal-cli -a <account> listGroups`.
A direct chat is served when any of the sender's identifiers is listed, so list
the account UUID for a sender who hides their phone number.

## Filtering rules

Both directions fail closed: a line passes only when it matches an allowlist
rule below.

From the command to the program:

- A JSON-RPC response.
- A `receive` notification whose envelope holds a `dataMessage` from a served
  chat, including text, attachments, polls, votes, and poll terminations.

Every other line is dropped: messages from other chats, edits, messages the
account sent from its other devices, receipts, typing indicators, other sync
messages, stories, non-JSON lines, and unrecognized notifications.
When a dropped message, edit, or sent-message sync belongs to an unserved chat,
`signal-filter` removes the files `signal-cli` saved for it: attachments, link
preview images, quoted attachment thumbnails, shared contact avatars, and their
paired `.preview` files.
Removal is best-effort; files saved outside `--attachments-dir` remain on disk.

From the program to the command, a request passes only when:

- its method is `send`, `sendTyping`, `sendPollCreate`, `sendPollVote`, or
  `sendPollTerminate`;
- every parameter is in `signal-filter`'s allowlist for that method;
- it specifies at least one target in `recipient` or `groupId` (each a string or
  an array of strings), and every target is a served chat;
- `attachments`, when present, is an array of base64 data URIs.

`send` allows `recipient`, `groupId`, `attachments`, `message`, `textStyle`,
`mention`, `quoteTimestamp`, `quoteAuthor`, and `quoteMessage`.
`sendTyping` allows `recipient`, `groupId`, and `stop`.
`sendPollCreate` allows `recipient`, `groupId`, `question`, `options`, and
`noMulti`.
`sendPollVote` allows `recipient`, `groupId`, `pollAuthor`, `pollTimestamp`,
`options`, and `voteCount`.
`sendPollTerminate` allows `recipient`, `groupId`, and `pollTimestamp`.
Parameters are allowlisted rather than denylisted because `signal-cli` accepts
parameters under multiple aliases: `groupIds`, `group-id`, `username`, and
`noteToSelf` are all refused, as are `attachment` and `option`.

Each attachment must have the form
`data:<type>/<subtype>[;filename=<name>];base64,<data>`, with lowercase `data:`
and `;base64`, and a non-empty, padded base64 payload.
File paths are refused because `signal-cli` would read any file accessible to
its OS user, whereas inline data only sends bytes the program already has.
Use `signal-cli` 0.14.9 or later when sending attachments.
When an upload fails, older versions include the full attachment URI, including
its base64 payload, in the JSON-RPC error response.
`signal-filter` forwards responses back to the program, so a program that logs
error responses would write the file contents into its log.

A refused request never reaches the command and is answered with a JSON-RPC
error carrying its `id`.

## Logging and stderr

On stderr, `signal-filter` logs one line for each dropped message (noting
whether its chat was a group or direct chat) and one line for each refused
request (including the method name only when it is an allowed method).
The first time none of a dropped message's attachments is found in
`--attachments-dir`, it logs a warning naming the directory it checked.
It never logs a chat ID, sender, name, message text, attachment filename, or
parameter value.

The command's stderr passes through unchanged.
Because `signal-cli` can log sender identifiers at its default verbosity, run it
with `--scrub-log` to mask phone numbers, account UUIDs, and group IDs.
Note that `--scrub-log` does not mask file paths, and `signal-cli` logs the path
of an attachment it fails to save, which includes the original file extension.
At trace verbosity (`-vv` or higher), `signal-cli` logs every request in full,
including message text and attachment data; `--scrub-log` does not mask this
content, so keep trace logging off when sending private files.

## Process lifecycle

`signal-filter` exits with the command's exit code, or `128 + signal` when the
command is terminated by a Unix signal.
When its stdin closes or it receives `SIGTERM` or `SIGINT`, it closes the
command's stdin and waits up to five seconds for it to exit before sending
`SIGKILL`.
After the command exits, `signal-filter` spends at most one second draining
remaining output, so a stalled reader cannot block shutdown.

## Limits

- Guards against accidental leaks, not a hostile program: any process running as
  the same user can invoke `signal-cli` directly.
- Each machine configures its own served chats; nothing verifies across machines
  that a chat is served by only one program.
- Does not inspect the wrapped command's flags or `signal-cli`'s configuration.
  Passing `--send-read-receipts` still marks messages in unserved chats as read,
  and setting `--data-dir` (or `dataDir` in `signal-cli`'s `config.json`)
  requires a matching `--attachments-dir` for best-effort attachment cleanup.
- Supports one account per process, so the wrapped command must pass `-a`.
  Without `-a`, `signal-cli` receives for every account on the machine, and a
  contact writing to two accounts reaches the program through either.
  Requests in `signal-cli`'s multi-account mode carry an `account` parameter,
  which `signal-filter` refuses.

## Installing

```sh
cargo install --locked --path crates/contrib/signal-filter
```
