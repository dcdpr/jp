# Design live attachments, resolved again on each turn

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-18
- **Label**: domain=conversation
- **Label**: package=jp_cli
- **Label**: package=jp_config
- **Label**: package=jp_conversation
- **Label**: relevant-rfd=065
- **Label**: relevant-rfd=067
- **Label**: type=pre-rfd

Since T-24t2b2p a declared attachment is resolved once.
Its resources are stored on the chat request of the turn that attached it, and
every later request sends that stored content.
That suits a file the user wants reviewed.
It does not suit a declaration that exists to show current state.
This repository's config has several:

- the `stager` persona: the staged diff, the branch name, the untracked files
- the `committer` persona: the staged diff and the branch name
- the `default` persona: `cmd://date`
- `knowledge/rfd-priority.toml`: `jp rfd list --all`

A conversation continued after that state changed keeps sending the content of
its first turn.
`jp query --attach <url>` resolves a declaration again, but only for that
invocation, and a table-form entry has to be rewritten as its URL to name it.

A live attachment is a declaration that is resolved again on every turn.
RFD 065 omits it: see "Refresh changed resources automatically" under
Alternatives and "A refresh setting on a declaration" under Future Work.
A new snapshot on the newest turn changes no earlier message, but content that
differs on every invocation adds a copy per turn, so it has to be chosen per
declaration.

This ticket is done when an RFD draft answers the questions below.
No code before that.

## Constraint

What a request sends for turn N must not depend on any later turn.
Otherwise earlier messages change between invocations again, which is the
problem T-24t2b2p removed (T-1xt7t6v).

## Questions for the RFD

- **How a declaration opts in.** A declaration is a URL, or a table of `type`,
  `path`, and `params`, and `params` become query parameters the handler reads.
  The canonical URL is also the identity that recorded resources list
  (`attachment_identity`).
  Decide where the setting lives, and whether changing it makes a different
  declaration.
- **What is recorded when the content changed.** Three candidates:
  1. The full content, as a new snapshot on the current request.
     Each stored turn stands alone.
     Costs one copy per change, in `events.json` and in every later request.
  2. A diff against the previous content, stored in place of the content.
     The content at turn 3 is then the snapshot of turn 1 with the diff of turn
     2 applied, so resolving has to rebuild it before it can compare.
     A fork that omits the turn holding the base breaks the chain.
  3. The full content stored on every changed turn, with the request sending a
     diff in its place.
     Storage stays self-contained.
     The form a turn was sent in has to stay fixed once it is sent (see
     Constraint): a setting that switches between full content and diffs would
     rewrite earlier messages unless the choice is recorded per turn.
- **What the model can still see.** A diff is only readable next to its base.
  A summary that replaces the turn holding the base (RFD 064) removes the base
  from the request, and RFD 147 proposes stripping resources from user messages.
  Decide what a later turn sends when its base is hidden.
- **Several resources per declaration.** A glob pattern or a search resolves to
  a set.
  Decide how two sets are compared (the resource URI is the obvious key), and
  how the model learns that a file no longer matches, for which there is no
  resource to record.
- **Binary resources.** An image or a PDF has no text diff.
- **Unchanged content.** Recording nothing keeps the turn free, and needs a
  comparison with the last recorded content.
  RFD 067 proposes replacing duplicate resources in a request by URI and
  checksum.
  Say how the two relate.
- **Cost and failure of resolving on every turn.** `TurnInputs::collect` waits
  for every declaration it resolves before the turn starts, so each live
  declaration adds a command run or a fetch to every query, including delegated
  ones.
  A declaration that fails to resolve aborts the query before a turn is written
  (RFD 065, "Resolution logic").
  Decide whether a live declaration that fails on a later turn does the same, or
  keeps its last snapshot with a warning.
- **Telling the assistant in place of attaching.** RFD 065 also lists notifying
  the assistant that a snapshot is stale (RFD 011) and leaving it to attach
  again (RFD 145).
  Say which cases a setting covers that the notification does not.
