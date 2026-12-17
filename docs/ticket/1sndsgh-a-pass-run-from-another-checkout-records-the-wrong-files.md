# A pass run from another checkout records the wrong files

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-27
- **Label**: domain=plugins
- **Label**: relevant-rfd=136
- **Label**: type=bug

Every checkout of a workspace shares a single review store, and a review does
not record which checkout created it.
Running a pass from another checkout snapshots that checkout's working tree as
the review's next version and edits the files in that checkout.
Identified by reading the code, and reproduced through `review_start`
(T-1sndsgh#1).

## What happens

Without `plugins.command.review.options.dir`, the store is `review/` in the
user-workspace directory (`Options::store_dir`).
That directory is found by workspace ID, so every git worktree of a repository
resolves to the same store.
The store also has one server lock (`.serve.lock`), so one `jp review serve`
runs per workspace, in whichever checkout it was started from.

A review tracks its files by path relative to the workspace root
(`Review::paths`), and every read of the working tree joins those paths onto the
root of the process reading (`snapshot.rs`).
Six calls read the working tree for an existing review:

| Call                                                | What it does with the files                            |
| --------------------------------------------------- | ------------------------------------------------------ |
| `api::detail`                                       | Compares them with the latest version, for the notice. |
| `api::record` (`POST /api/reviews/{id}/versions`)   | Records them as a new version.                         |
| `jp review comment --at` (`src/comments.rs`)        | Records them, then reads the lines the comment is on.  |
| `submit::start`                                     | Records them before the pass is sent.                  |
| `submit::finish`                                    | Records them when the pass's turn ends.                |
| `review_comment` (`Writer::comment`, `src/tool.rs`) | Records them, then anchors the comment.                |

With a review started in checkout A, and `jp review serve` or `jp review submit`
run in checkout B: the review is listed and opens, Send records B's copies as
the next version, the turn runs in B and edits B's files, and the version
recorded when it ends holds them.
The comments of the review are then placed against text the reviewer never read.

## Proposal

Record the checkout a review was started in, and refuse to read the working tree
for it from another.

- **The record.** Every path that creates a review writes the canonical
  workspace root to a file in the review's directory, beside `.lock` and
  `.pass`.
  It stays out of `review.json`: it is an absolute path on one machine, and a
  store can be committed.
- **The check.** The six calls share one check, made before the working tree is
  read: the review's checkout is this one.
  A refusal names the review's checkout, and for a pass says to run it from
  there: `jp review submit` in that checkout, or a server started there.
- **Reading stays open.** `jp review show`, `jp review diff`, and the `GET`
  endpoints answer for any review, since versions and comments are read from
  blobs.
  A comment written in the browser is anchored to a recorded version, so it is
  allowed too.
  `GET /api/reviews/{id}` says when a review belongs to another checkout and
  reports no working-tree change for it; the browser UI disables Send and hides
  the snapshot notice.
- **A checkout that is gone.** When the recorded directory no longer exists, the
  review belongs to no other checkout: the next pass run on it adopts it, and
  records its own root.
- **A review without a record**, as every review has today, and as one from a
  committed store has on another machine, behaves as it does now.

One server reads and comments on the reviews of every checkout this way, and
sends passes only for its own.
Running a pass in another checkout from the same server needs the host to
address checkouts ([RFD 114]); the record then says where a pass goes, and the
refusal becomes routing.

- [ ] Record the checkout when a review is created, from every path that creates
      one
- [ ] Check it before the working tree is read for an existing review, with a
      test per call
- [ ] Adopt a review whose checkout is gone on its next pass
- [ ] Say on `GET /api/reviews/{id}` when a review belongs to another checkout,
      and disable Send and the snapshot notice for it in the browser UI
- [ ] Write the server's canonical root into the store beside its address
- [ ] Have `where_to_read` (`review_start`) compare that root with its own, and
      name both checkouts when they differ (T-1sndsgh#1)
- [ ] Describe the record and the check in [RFD 136]'s Store section

## Comments

-----

- **From**: jp
- **Date**: 2026-12-17T09:56:32Z

Reproduced on 2026-12-17, by a different route than the six calls above.

1. `jp review serve` was running in one worktree (`jp-review-improvements`).
2. From another worktree (`fast-output2`), `review_start` created R-0cvn323 for
   `docs/rfd/153-production-code-does-not-panic.md`, a file untracked and
   present only in `fast-output2`.
   It recorded version 2 from `fast-output2`, and its reply gave the reviewer
   the running server's URL.
3. Opening the review in the browser recorded version 3 through the server,
   which read the path from `jp-review-improvements`, found nothing, and
   recorded the file as absent.
   Version 2 stayed the only version with content, and later edits to the file
   in `fast-output2` never reached the review.

This adds a seventh call to the table: `where_to_read` in `src/tool.rs`, used by
`review_start`.
It reads only the server's address from the store, so it points the reviewer at
whichever server holds the store's lock, whatever checkout that server serves.
With the proposal's check in place, that server would refuse to record or run
passes for the review, but the reviewer would still be sent to it.

Added to the proposal, and to the checklist above:

- `jp review serve` writes its canonical root into the store beside the
  address it already writes.
- `where_to_read` compares that root with the root the tool runs in, and when
  they differ names both checkouts and says to run `jp review serve` in the
  review's checkout, after stopping the other server, since one server runs per
  workspace.

[RFD 114]: ../rfd/114-plugin-workspace-scope-and-addressing.md
[RFD 136]: ../rfd/136-review-engine-for-workspace-files.md
