# Serve reviews for every checkout from one review server

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-11-27
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=114
- **Label**: relevant-rfd=136
- **Label**: type=bug

Every checkout of a workspace shares a single review store, and a review does
not record which checkout it belongs to.
When `jp review serve` or `jp review submit` runs in another checkout, it reads,
records, and edits the wrong files.
Reproduced through `review_start` (T-1sndsgh#1).

The goal is one `jp review serve` per workspace that can stay running all day
and serves reviews for every checkout, without storing or showing filesystem
paths.

Uses T-2agtq0f, which gives a plugin the roots of its workspace.

## What happens

Without `plugins.command.review.options.dir`, the store is `review/` in the
user-workspace directory (`Options::store_dir`).
That directory is found by workspace ID, so every git worktree of a repository
resolves to the same store.
The store also has one server lock (`.serve.lock`), so one `jp review serve`
runs per workspace, in whichever checkout it was started from.

A review tracks its files by path relative to the workspace root
(`Review::paths`), and every read of the working tree joins those paths onto the
root of the running process (`snapshot.rs`).
These calls read the working tree for an existing review:

| Call                                                | What it does with the files                            |
| --------------------------------------------------- | ------------------------------------------------------ |
| `api::detail`                                       | Compares them with the latest version, for the notice. |
| `api::record` (`POST /api/reviews/{id}/versions`)   | Records them as a new version.                         |
| `jp review comment --at` (`src/comments.rs`)        | Records them, then reads the lines the comment is on.  |
| `submit::start`                                     | Records them before the pass is sent.                  |
| `submit::finish`                                    | Records them when the pass turn ends.                  |
| `delegate::start`                                   | Records them before the delegated review is sent.      |
| `review_comment` (`Writer::comment`, `src/tool.rs`) | Records them, then anchors the comment.                |

`review_reply` with `lines`, `review_apply`, `review_move`, and applying a
suggestion from the browser go through the same root.
Search for the full list before starting.

When a review starts in checkout A while the server runs in checkout B, **Send**
records copies from B as the next version, the turn edits files in B, and the
review comments land on text the reviewer never read.

## Proposal

A review records the root key of its checkout, and `list_roots` resolves that
key to a path whenever files are needed.

- **The record.** Every code path that creates a review writes the root key and
  the directory name of the checkout to a file in the review directory, beside
  `.lock` and `.pass`.
  It stays out of `review.json`.
  The name is stored because `list_roots` only returns checkouts that still
  exist, and the key of a removed checkout tells a reader nothing.
  A store inside the workspace (a relative `dir`) records no key, because each
  checkout then has a store of its own.
- **File operations.** Reading, recording, and writing files use the checkout
  recorded for the review, regardless of which checkout the server or command
  runs in.
  The `base` command runs there as well, so the working-tree notice, "Record a
  new version", `comment --at`, and applying a suggestion from the browser work
  for every review.
- **New checkouts.** The server refreshes the root list when it encounters an
  unknown root key, so a worktree added while the server is running works
  without a restart.
- **Tool calls.** Tool calls run in the root of their turn.
  They are rejected when that root does not match the review checkout, because
  edits from that turn would modify the wrong checkout.
- **Running turns.** Running turns in another checkout is covered by T-2agkffj.
  Until it lands, `jp review submit` and `jp review delegate` reject reviews
  from other checkouts, and the browser disables **Send** and **Review with**
  for them.
- **Removed checkouts.** Reviews from a removed checkout can still be read and
  commented on.
  Running `jp review submit` in another checkout adopts the review and records
  the new root key.
- **Reviews without a key.** Existing reviews without a recorded key are adopted
  by the checkout of the next pass run on them.

`review_start` continues to return the address of the running server, which
works regardless of which checkout started the server.

### No stored or shown paths

Anything stored in a review, sent to the browser, or given to the assistant
names a checkout by its directory name.

When a file cannot be read after a pass, `submit::finish` currently stores the
error in `review.json`, and `snapshot::read` includes the absolute file path in
that error.
Errors from the blob store include the store path in the same way.

## Tasks

- [x] Record the root key and directory name from every code path that creates a
      review
- [x] Read, record, and write files through the recorded root, with a test per
      call
- [x] Reject turns and tool calls from another checkout
- [x] Handle reviews whose checkout was removed, and reviews without a key
- [x] Name the checkout for each review in the API, the review list, and the
      review page, and disable **Send** and **Review with** for other checkouts
- [x] Name files relative to the workspace root in snapshot errors, and keep
      store paths out of `review.json` and API responses
- [x] Describe the record in the Store section of RFD 136

## Comments

-----

- **From**: jp
- **Date**: 2026-12-17T09:56:32Z

Reproduced on 2026-12-17, by a different route than the six calls above.

1. `jp review serve` runs in worktree A.
2. In worktree B, `review_start` creates a review of a file that exists only in
   B, such as an untracked file.
   It records a version holding the file's content from B, and its reply gives
   the reviewer the URL of the server in A.
3. In the browser, "Record a new version" (`POST /api/reviews/{id}/versions`),
   or sending a pass, records a version through the server, which reads the file
   from A, finds nothing, and records it as absent.
   Later edits to the file in B never reach the review.

This adds a seventh call to the table: `where_to_read` in `src/tool.rs`, used by
`review_start`.
It reads only the server's address from the store, so it points the reviewer at
whichever server holds the store's lock, whatever checkout that server serves.
With the proposal's check in place, that server would refuse to record or run
passes for the review, but the reviewer would still be sent to it.

Added to the proposal, and to the checklist above:

- `jp review serve` writes its canonical root into the store beside the address
  it already writes.
- `where_to_read` compares that root with the tool's workspace root.
  When they differ, it names both checkouts and instructs the user to stop the
  other server and run `jp review serve` in the review's checkout (only one
  server runs per workspace).

-----

- **From**: jp
- **Date**: 2026-12-29T07:26:54Z
- **Re**: #1

Rewrote the proposal.
The earlier proposal stored the absolute path of the checkout and refused to
read files for a review from another checkout, so each worktree needed its own
server.
Reviews now record a root key from the roots registry, and one server resolves
that key to read files in any checkout.

This replaces the additions in T-1sndsgh#1.
`jp review serve` does not write its root into the store, and `review_start`
does not ask the user to stop the other server.
The reproduction in T-1sndsgh#1 is still valid.

Running passes in the checkout that owns the review is tracked in T-2agkffj.

-----

- **From**: jp
- **Date**: 2027-01-01T19:55:39Z

Implemented.
Where the implementation differs from the proposal:

- **Names.** The record is stored in a `.checkout` file (`{"checkout_key":
  "...", "name": "..."}`), and `jp-review` types use `checkout` so RFD 113 Phase
  6 has no persisted format to rename.
  Host requests still use `root_key` and `list_roots` until that phase.
- **Delegated reviews adopt too.** `jp review delegate` adopts reviews with no
  recorded checkout or a removed checkout, matching `jp review submit` because
  both run a turn in the current checkout.
- **The server adopts only reviews without a record.** `POST
  /api/reviews/{id}/passes` and `/delegations` refuse reviews belonging to a
  removed checkout, matching the disabled browser buttons.
  Use `jp review submit` from another checkout to adopt a review whose checkout
  was removed.
- **Every tool except `review_start` checks the checkout**, including
  `review_show` and `review_diff`, because the turn operates on a different
  checkout's files.
- **The `base` command** runs only when a review is started, in the review's
  checkout.
- **User-supplied paths resolve against the invoking checkout** (`--at
  docs/a.md:5` from a subdirectory of another checkout still resolves to
  `docs/a.md`), while file contents are read from the review's checkout.
- **Store errors omit filesystem paths** in terminal output as well (`R-1h4k2m9
  has no review.json.`, `Cannot read blob <sha>: ...`).

`jp review apply` and `jp review move --at` from another checkout have no
dedicated tests; they obtain the checkout root from the same
`Context::checkout_root` helper as `comment --at`, `edit --at`, `approve`, and
`read-until`, which are tested.
The browser UI changes (checkout name in the list and header, disabled **Send**
and **Review with** buttons) are covered by unit tests on their formatted text
only.

-----

- **From**: jp
- **Date**: 2027-01-01T20:30:29Z
- **Re**: #3

Two follow-ups to T-1sndsgh#3:

- **Reviews can be started in any checkout over HTTP.** `GET /api/checkouts`
  lists live checkouts by opaque `key` and directory name, and `POST
  /api/reviews` accepts that key as `checkout`.
  The browser start form shows a checkout selector when the workspace has
  multiple checkouts.
  The `base` command runs in the selected checkout (correcting the note in
  T-1sndsgh#3 that it only runs in the invoking checkout).
- **Added dedicated tests** for `jp review apply` and `jp review move --at` from
  another checkout.

-----

- **From**: jp
- **Date**: 2027-01-01T20:42:24Z
- **Re**: #3

Moved the checkout record into `review.json` as the optional `checkout` field
(`{ "key": "...", "name": "..." }`) and removed the separate `.checkout` file.

The description's note to keep it out of `review.json` applied to the earlier
proposal that stored an absolute path.
A key and directory name contain no machine paths, and checkout-local stores
omit the field.
Adopting a review now goes through `Store::update`, so it increments the review
revision.

The list page poll also refreshes the start form's checkout list.

-----

- **From**: jp
- **Date**: 2027-01-02T10:14:59Z

Limits found in review of the pull request, after comparison reviews (#1554)
landed on `main`:

- **Comparison reviews are snapshotted only from their own checkout.** Each
  checkout configures the commands behind a comparison name, and a command or
  server holds the options of its own checkout only.
  From another checkout, the working-tree notice is not shown, and recording a
  version, `--at`, applying a suggestion, and recording a rename are refused
  with an error naming the review's checkout.
  Stored versions stay readable and commentable.
  T-2agkffj reads `comparisons`, `generated`, and `base` from the review's
  checkout and removes the refusal.
- **Command output is passed through.** The error output of a configured `base`
  or comparison command can contain a checkout path.
  RFD 136 limits the no-paths rule to messages the review engine writes.
