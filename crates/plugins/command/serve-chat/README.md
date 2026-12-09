# jp-serve-chat

A command plugin (`jp serve chat`) that relays messages from a chat app to JP
turns and sends the assistant's answers back.

The plugin acts as a bridge.
It does not call models, hold LLM credentials, or execute tools.
Instead, the `jp` host runs each message as a turn under the configured persona,
and the bridge sends the turn's final response back to the chat.

| Concern                                  | Owner  |
| ---------------------------------------- | ------ |
| Receiving and sending chat messages      | Plugin |
| Chat and sender allowlists               | Plugin |
| Conversation routing                     | Plugin |
| Locking, pulling, and checking the clone | Plugin |
| Model calls, tools, conversation storage | Host   |

## How a message becomes a turn

- Only chats listed in `chats` are served.
  A message from any other chat is dropped as it is read from `signal-cli`,
  before anything else sees it: its saved attachments are removed, and the log
  records only `Dropped message from unserved chat.` and whether the chat was a
  group or direct.
- In a served chat, only messages from configured senders are answered; messages
  from unknown senders are dropped and logged without their text.
- Each chat gets one conversation per day, or per week with `rollover` set to a
  weekday, local-only and expiring after `conversation_ttl`.
- One turn runs at a time, as the person whose message started it.
  A later message from that person in the same chat is injected into the running
  turn as a reply (like `[r] Reply` in the terminal), one reply at a time and in
  the order the messages were sent.
  Any other message is queued: consecutive messages from one person in one chat
  become one turn, and a different person's message becomes a turn of its own.
- Each turn sets `user.name` to the sender's name and sets the `assistant`
  option on `jp ticket`, `jp rfd`, and `jp wiki` to `<Name> via jp` (for
  example, `Ada Client via jp`).
- Turns run non-interactively, so tools configured with `run = "ask"` execute
  without prompting.
  Before each turn, the bridge reads the configured tools from the host and
  prepends a `--cfg` override that disables all of them before applying the
  persona, so only the tools enabled by name in the persona are active.
  If the tool list cannot be read or contains a tool name with a `.` (which
  `--cfg` key assignment cannot address), the turn is refused.
- If `jp serve chat` receives a shutdown signal or `signal-cli` exits while a
  turn is running, the bridge stops the turn (on shutdown) or waits for it to
  finish (when `signal-cli` exits), verifies the working tree, and only then
  releases the checkout lock and exits.

When a shutdown signal arrives, JP terminates a plugin if it has not exited
within `shutdown_timeout_secs` (5 seconds by default, configured under
`plugins.command.'*'.shutdown_timeout_secs` or per plugin).
Set `plugins.command.serve-chat.shutdown_timeout_secs` high enough for the
bridge to stop an active turn and verify the working tree, while keeping it
below the process supervisor's stop timeout:

```toml
[plugins.command.serve-chat]
shutdown_timeout_secs = 60
```

## Group chats

A message that mentions the bridge's account, or replies to one of its messages,
reaches the turn marked `(to you)`, as in `Ada Client (to you): what's next?`.

Without `decide`, every other group message from a configured person becomes a
turn too, and the persona decides whether to answer it.
A turn that answers with exactly `NO_REPLY` sends nothing back, which is how the
assistant stays out of a conversation between people; the typing indicator still
shows while the turn runs, and the turn still costs a model call.

With `decide`, the bridge first asks a small model what to do with each message,
and runs a turn only for the ones it should answer:

```toml
[plugins.command.serve-chat.options.decide]
# Any server that takes System One requests, such as a local model.
url = "https://api.typesafe.ai/v1/systemone"
model = "jev-latest"
# The token is read from this environment variable, and the bridge refuses to
# start without it. Set it to "" for a server that asks for no token.
api_key_env = "JEV_API_KEY"
threshold = 0.5
```

The model answers one `choice` question, picking one of:

| Action             | What the bridge does                                         |
| ------------------ | ------------------------------------------------------------ |
| `answer`           | Runs a turn for the message, or hands it to the running one  |
| `ignore`           | Nothing; the message is for the other people in the chat     |
| `new_conversation` | Replies that the next message starts a new conversation      |
| `compact`          | Compacts the conversation now, and replies with what changed |

The last two are commands.
Every message is offered all four, in group and direct chats alike, and the
decide model judges whether a message asks for a command; no @mention is needed.

`compact` sends the host the compaction rules configured in `options.compact`
and replies with a summary of the compacted turns.
Turn indices are 1-based from the start of the conversation or negative from the
end (`-1` is the last turn), and both bounds are inclusive.
By default, it strips reasoning and tool calls from turns `2` through `-2`
without calling a model:

```toml
[[plugins.command.serve-chat.options.compact]]
from = 2
to = -2
reasoning = {}
tool_calls = { mode = "strip" }
```

Several compactions can apply at once, such as summarizing the older turns and
stripping tool results from the rest:

```toml
[[plugins.command.serve-chat.options.compact]]
from = 1
to = -6
summary = { generate = { model = "haiku" } }

[[plugins.command.serve-chat.options.compact]]
from = -5
to = -2
tool_calls = { mode = "strip_responses", over_bytes = 4096 }
```

`tool_calls.mode` accepts `strip`, `strip_requests`, `strip_responses`, or
`omit`.
`summary` accepts `{ text = "..." }` for a verbatim summary or `{ generate = {
model, instructions, context } }` (all keys optional) to generate one with a
model.
Compaction is atomic: if any rule fails (for example, because its range selects
no turns), none of the rules are applied.

Messages arriving while a compaction is running stay queued until it finishes; a
compaction request sent while a turn is already running in that chat is refused
because the turn holds the conversation lock.

- The bridge applies the chosen action only when its probability is at least
  `threshold`; below that threshold, or if the decide API fails, the bridge
  defaults to answering (and logs API failures).
- A message classified as `ignore` starts no turn, even if it mentions the bot.
- Each decide request includes the chat's last eight lines (including the
  assistant's answers) so short follow-ups such as "why?" have context.
  Those lines are sent to `decide.url`.
- Messages are classified one at a time in arrival order so a follow-up cannot
  overtake an earlier message.
  A follow-up from the active turn's sender that is classified as `answer` is
  delivered as an in-turn reply.
- The persona's `NO_REPLY` sentinel still applies to turns that run.

Signal mentions may reference the bridge's account by UUID (ACI) instead of
phone number.
Set `signal.account_id` to the bridge account's UUID so those mentions are
recognized (look for `sourceUuid` on messages from the bridge's number in
`signal-cli -o json receive`).

### Injected context

When `decide` is configured, the bridge can run pre-turn context lookups for a
message and append the output under an `# Auto-Injected Context` heading, so the
assistant has the context without calling a tool:

- **References**: for each distinct match of an `inject.references` regex in the
  message (up to five per message), the bridge runs that reference's command
  with `{0}` replaced by the full match and `{1}`, `{2}`, ... by capture groups.
- **Packs**: the decide request includes a second `choice` question asking which
  pack in `inject.packs` (or `none`) the assistant needs, and runs the selected
  pack's command when its probability is at least `inject.threshold`.
  Each pack's `when` field is the criterion description sent to the decide
  model.

<!-- end list -->

```toml
[[plugins.command.serve-chat.options.inject.references]]
pattern = '\bT-[0-9a-z]{7}\b'
command = ["jp", "ticket", "show", "{0}"]

[plugins.command.serve-chat.options.inject.packs.oldest]
when = "The last message asks which tickets are the oldest, or were filed first."
title = "Tickets, oldest first"
command = ["jp", "ticket", "list", "--order", "filed"]

[plugins.command.serve-chat.options.inject.packs.newest]
when = "The last message asks what was filed recently."
title = "Tickets, newest first"
command = ["jp", "ticket", "list", "--order", "filed:desc"]

[plugins.command.serve-chat.options.inject.packs.due]
when = "The last message asks what is due, overdue, or has a deadline."
title = "Open tickets, due soonest first"
command = ["jp", "ticket", "list", "--status", "todo", "--order", "due"]

[plugins.command.serve-chat.options.inject.packs.done]
when = "The last message asks what was finished or shipped."
title = "Done"
command = ["jp", "ticket", "board", "--status", "done", "--limit", "20"]
```

Packs are read from configuration at startup; adding or removing a pack requires
no code change.

- Commands run concurrently in the workspace root with a 10-second timeout per
  command.
  Each command's output is truncated to `inject.max_chars` characters.
- Failed lookups are logged (`Context lookup failed.`) and omitted; the turn
  still runs without them.
- Lookups run only for messages classified as `answer`.
- `Message classified.` logs the selected pack and its probability, and `Context
  looked up.` logs the completed lookups, failure count, and duration.
- The injected section stays in the conversation with the lookup date so later
  turns treat it as a snapshot.

## The checkout

The bridge never commits changes.
Files written by a turn stay uncommitted in the working tree until you pull them
into a local review worktree with `just chat-take`, which then resets the
bridge's working tree.

- Each turn holds an exclusive `flock` on `git rev-parse --git-path
  jp-serve-chat.lock`.
  `just chat-take` acquires the same lock via `take.sh` on the remote host and
  aborts on any command failure before resetting the checkout.
- The clone is pulled (`--ff-only`) before a turn and every `pull_interval`,
  only while the working tree is clean.
- After each turn, every modified or untracked path must be under
  `checkout.writable`.
  If any path is outside those directories, the bridge pauses new turns,
  notifies the chat and the configured `admin`, and waits until the working tree
  is clean again.

Non-empty `git status --porcelain` output indicates uncommitted changes ready to
take.

## Attachments

`signal-cli` saves received files (images, documents) under
`<data-dir>/attachments`.
The bridge looks for them in `$XDG_DATA_HOME/signal-cli/attachments`, or in
`signal.attachments_dir` if configured.
Set `signal.attachments_dir` when `signal-cli` uses a custom data directory (for
example, via `dataDir` in its `config.json`).
The model can't open them, so the turn reads one line per file instead:

```text
Ada Client: Search crashes like this
[Attached crash.png (image/png), saved on the bridge's machine at /var/lib/jp-bridge/.local/share/signal-cli/attachments/Xd9f2a.png]
```

The assistant can put that path into a ticket, and a maintainer copies the file
off the bridge's machine (`scp`).
Nothing removes old attachments from served chats; prune the directory yourself
if it grows.
`signal-cli` downloads attachments from every chat the account is in, along with
link preview images, thumbnails of quoted attachments, and shared contacts'
avatars.
When the bridge drops a message from an unserved chat, including an edit or a
message sent from another linked device, it removes the files `signal-cli` saved
for it.
Removal is best-effort: files outside the known attachment fields or in another
directory remain on disk.
The first time none of a dropped message's expected files are found, the bridge
logs a warning with the directory it checked.

Set `signal.ignore_attachments = true` to stop `signal-cli` from downloading
attachments.
It still fetches long message bodies (which Signal transmits as attachments), so
long messages arrive intact.
An attachment then reaches the turn as `[Attached … (image/png), which the
bridge couldn't save]`.

## Sharing a Signal account

Signal delivers every message to each device linked to an account, so a bridge
linked to an account that another program also uses receives that program's
chats too.
`chats` keeps them apart: list only the chats this bridge serves.
The other program can run its own `signal-cli` through `signal-filter`
(`crates/contrib/signal-filter`), which applies the same checks.

- `signal-cli` runs with `--scrub-log`, which masks phone numbers, account
  UUIDs, and group IDs in the lines it writes to stderr; the bridge logs those
  lines at INFO, truncating each line after `attachments/` so attachment file
  names are not logged.
- `signal-cli` still sends read receipts for messages in chats the bridge
  doesn't serve.
- `signal-cli` still receives and decrypts every chat's messages on the bridge's
  machine; `chats` keeps them out of the bridge, not off the machine.

## Setting it up

1. Install `signal-cli` (keep it current: releases older than three months may
   stop working), and register the bridge's own account:

   ```sh
   signal-cli -a +31600000000 register
   signal-cli -a +31600000000 verify 123-456
   ```

2. Clone the repository, and install `jp`, the ticket, RFD, and wiki plugins,
   and this plugin (`JP_INSTALL=1 just _install-serve-chat`).

3. Create a configuration file outside the repository (since it contains phone
   numbers), for example `bridge.toml`:

   ```toml
   [plugins.command.serve-chat]
   run = "allow"
   
   [plugins.command.serve-chat.options]
   persona = "personas/planner"
   admin = "maintainer"
   
   [plugins.command.serve-chat.options.signal]
   account = "+31600000000"
   
   [plugins.command.serve-chat.options.people.maintainer]
   name = "Max Maintainer"
   signal = "+31611111111"
   
   [plugins.command.serve-chat.options.people.client]
   name = "Ada Client"
   signal = "+31622222222"
   
   # The chats the bridge serves: a group by its ID (`signal-cli -a <account>
   # listGroups`), or a direct chat with someone in `people`.
   [plugins.command.serve-chat.options.chats.team]
   group = "Z3JvdXA="
   
   [plugins.command.serve-chat.options.chats.maintainer]
   direct = "maintainer"
   ```

   If `persona` is omitted, turns run with the workspace defaults, which do not
   enable any tools.

4. Run the bridge from the clone:

   ```sh
   jp --cfg @/path/to/bridge.toml serve chat
   ```

   Add `-vv` to see the bridge's structured logs, including dropped messages,
   failed turns and pulls, and timing fields for each `decide` call and turn.

5. Pull uncommitted changes from the bridge into a local review worktree:

   ```sh
   just chat-take bridge-host src/jp
   ```

## Adding someone

The first time an unconfigured sender writes in a served group, the bridge
prints their identity and a `[plugins.command.serve-chat.options.people.<key>]`
snippet to allowlist them:

```text
Ada Client (33333333-3333-4333-8333-333333333333) wrote in group:Z3JvdXA=, and isn't configured, …

[plugins.command.serve-chat.options.people.ada-client]
name = "Ada Client"
signal = "33333333-3333-4333-8333-333333333333"
```

Copy the snippet into `bridge.toml`, adjust `name` if needed, and restart the
bridge.
To answer them in a direct chat as well, add a `chats` entry with `direct` set
to their key; a direct chat that isn't in `chats` is dropped without a snippet.
The `signal` field uses the sender's account UUID when available so the
allowlist still matches if the sender hides their phone number.
Each unknown sender is printed at most once per run.

## Options

`rollover` controls when each chat starts a new conversation: `daily` (default)
or a weekday name such as `sunday` for weekly rollover.
A day starts at midnight in the bridge's time zone: `TZ` when it is set, the
system setting otherwise.
`conversation_ttl` must be at least as long as the rollover period (`24h` for
daily, `7d` for weekly).

`cfg` is a list of extra `--cfg` overrides applied after `persona` on every
turn.
Use it to tune turn settings in `bridge.toml` without modifying tracked files in
the bridge's checkout (which would pause the bridge):

```toml
[plugins.command.serve-chat.options]
persona = "personas/planner"
cfg = ["assistant.model.id=haiku", "assistant.model.parameters.reasoning=off"]
```

Overrides in `cfg` are passed on every query, so they take effect on the next
turn even within an existing conversation.

| Option                      | Default                                |
| --------------------------- | -------------------------------------- |
| `persona`                   | none                                   |
| `cfg`                       | none                                   |
| `admin`                     | none                                   |
| `rollover`                  | `daily`                                |
| `conversation_ttl`          | `7d`, or `14d` with a weekly rollover  |
| `signal.account`            | required                               |
| `signal.account_id`         | none                                   |
| `signal.command`            | `signal-cli`                           |
| `signal.attachments_dir`    | `signal-cli`'s attachments directory   |
| `signal.ignore_attachments` | `false`                                |
| `decide.url`                | `https://api.typesafe.ai/v1/systemone` |
| `decide.model`              | `jev-latest`                           |
| `decide.api_key_env`        | `JEV_API_KEY`; `""` sends no token     |
| `decide.threshold`          | `0.5`                                  |
| `decide.instructions`       | "What should the assistant do...?"     |
| `inject.threshold`          | `0.5`                                  |
| `inject.instructions`       | "Which of these would ... need...?"    |
| `inject.max_chars`          | `8000`                                 |
| `inject.packs`              | none                                   |
| `inject.references`         | none                                   |
| `people.<key>.name`         | required                               |
| `people.<key>.signal`       | none                                   |
| `chats.<key>.group`         | one of `group` or `direct`, required   |
| `chats.<key>.direct`        | one of `group` or `direct`, required   |
| `checkout.enabled`          | `true`                                 |
| `checkout.writable`         | `docs/ticket`, `docs/rfd`, `docs/wiki` |
| `checkout.pull_interval`    | `5m`                                   |
