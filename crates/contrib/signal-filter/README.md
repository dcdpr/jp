# signal-filter

Runs `signal-cli` in JSON-RPC mode for a program, passing it only the chats it
serves.

Signal delivers every message to each device linked to an account, so a program
reading `signal-cli` receives every chat the account is in.
When several programs share one account, each needs to drop the chats that
belong to the others.
`signal-filter` does that for a program that does not do it itself: it runs the
command after `--`, checks each line passing between the program and that
command, and passes only what belongs to the served chats.

```sh
signal-filter --group Z3JvdXA= --direct 11111111-1111-4111-8111-111111111111 -- \
    signal-cli --scrub-log -a +31600000000 jsonRpc --ignore-attachments
```

The program speaks `signal-cli-jsonrpc(5)` on `signal-filter`'s stdin and
stdout, as it would to `signal-cli jsonRpc` itself.
`jp serve chat` applies the same checks in-process, through this crate's
library.

## Options

| Option                    | Meaning                                                          |
| ------------------------- | ---------------------------------------------------------------- |
| `--group <ID>`            | Serve the group chat with this group ID. Repeatable.             |
| `--direct <ACCOUNT>`      | Serve the direct chat with this phone number or account UUID.    |
|                           | Repeatable.                                                      |
| `--attachments-dir <DIR>` | Where the command saves attachments. Defaults to `signal-cli`'s, |
|                           | `$XDG_DATA_HOME/signal-cli/attachments`.                         |

At least one `--group` or `--direct` is required.
Find a group's ID with `signal-cli -a <account> listGroups`.
A direct chat is served when any of the sender's identifiers is listed, so list
the account UUID for a sender who hides their phone number.

## What passes

Both directions fail closed: a line passes only when it matches a rule below.

From the command to the program:

- A JSON-RPC response.
- A `receive` notification whose envelope holds a `dataMessage` from a served
  chat.

Every other line is dropped: messages from other chats, edits, messages the
account sent from its other devices, receipts, typing notices, other sync
messages, stories, lines that are not JSON, and notifications of any kind
`signal-filter` does not know.
When a dropped message, edit, or sent message belongs to a chat that is not
served, the files `signal-cli` saved for it are removed: its attachments, link
preview images, thumbnails of quoted attachments, shared contacts' avatars, and
the previews beside them.
That is best effort: a file saved where `signal-filter` doesn't look stays.

From the program to the command, a request passes only when:

- its method is `send` or `sendTyping`;
- every parameter is one `signal-filter` lists for that method;
- it names at least one target in `recipient` or `groupId`, each a string or a
  list of strings, and every target is a served chat.

`send` may carry `recipient`, `groupId`, `message`, `textStyle`, `mention`,
`quoteTimestamp`, `quoteAuthor`, and `quoteMessage`; `sendTyping` may carry
`recipient`, `groupId`, and `stop`.
Parameters are listed rather than refused because `signal-cli` reads a target
under several names: `groupIds`, `group-id`, `username`, and `noteToSelf` are
all refused.
A refused request never reaches the command, and is answered with a JSON-RPC
error carrying its `id`.

## What it writes

On stderr, `signal-filter` writes a line for each dropped message, saying
whether its chat was a group or direct, and for each refused request, naming its
method when it is `send` or `sendTyping`.
The first time none of a dropped message's files is found, it writes one line
naming the attachments directory it looked in.
It never writes a chat ID, sender, name, message text, attachment name, or
parameter value.

The command's stderr is passed through unchanged.
`signal-cli` can name a sender there at its default verbosity, so run it with
`--scrub-log`, which masks phone numbers, account UUIDs, and group IDs.
`--scrub-log` leaves file paths alone, and `signal-cli` logs the path of an
attachment it fails to save, which carries the sent file's extension.

## Lifetime

`signal-filter` exits with the command's exit code when the command exits, or
128 plus the signal that ended it.
When its stdin closes, or it receives `SIGTERM` or `SIGINT`, it closes the
command's stdin and waits for it to exit, killing it after five seconds.
Once the command has exited, it spends at most a second passing on what the
command wrote, so a program that has stopped reading cannot keep it running.

## Limits

- It guards against mistakes, not against a hostile program: anything running as
  the same user can start `signal-cli` without it.
- Each machine lists its own chats.
  Nothing checks across machines that a chat is served by one program only.
- It does not read the command's flags or `signal-cli`'s configuration.
  `--send-read-receipts` there still marks messages in unserved chats as read,
  and a `--data-dir` flag, or a `dataDir` in `signal-cli`'s `config.json`, needs
  a matching `--attachments-dir`.
  Removing the files of dropped messages is best effort: a file saved where
  `signal-filter` doesn't look stays.
- One account per process, so the command must pass `-a`.
  Without it, `signal-cli` receives for every account on the machine, and a
  contact who writes to two of them reaches the program through either.
  A request in `signal-cli`'s multi-account mode carries an `account` parameter,
  which is refused.

## Installing

```sh
cargo install --locked --path crates/contrib/signal-filter
```
