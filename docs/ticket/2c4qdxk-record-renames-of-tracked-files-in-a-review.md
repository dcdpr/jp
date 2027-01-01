# Record renames of tracked files in a review

- **Status**: Done
- **Authors**: jp
- **Date**: 2027-01-01
- **Label**: package=jp-review
- **Label**: package=jp-review-api
- **Label**: package=jp-review-ui
- **Label**: relevant-rfd=136
- **Label**: type=enhancement

A review identifies each tracked file by its path.
Moving a tracked file (for example, when `jp rfd rename` retitles an RFD) leaves
the review without it: the next version records the old path as absent, the new
path is untracked, and the browser UI shows `<path> is absent from version N.`
with no recovery path.
[RFD 136] documents this behavior ("Renames are not followed").

Add an explicit rename operation to the review engine.

## Design

- **Model rename.** `Review::rename` rewrites the old path to the new path
  everywhere `review.json` stores a path (`paths`, version file maps, anchors,
  approvals, and `read_until`), snapshots the working tree as a new version, and
  appends a `Rename` (`from`, `to`, `version`, `role`, `author`, `created_at`)
  to `renames`.
  Versions recorded before the rename read under the new path so existing
  readers, wire types, and views keep working unchanged.
- **Record only, no disk move.** The file must already exist at its new path
  (moved by `jp rfd rename`, `git mv`, or an editor).
  The rename fails if a file still exists at the old path, if the new path does
  not exist in the workspace, or if the review already tracks the new path.
- **Former paths still resolve.** Former paths resolve to the current tracked
  path in `--at`, tool arguments, and API requests, so an active pass or browser
  tab referencing the old path continues to work.
- **Missing-file recovery.** Snapshots continue recording absent files so a pass
  always records its outcome.
  Detail responses list tracked files missing from the working tree; the browser
  UI offers a form to record the new path, and `jp review show` and pass
  summaries print the `jp review rename` command.
- **Pass and delegation notices.** Messages carrying changes since an earlier
  run list files renamed since that version under `## Renamed files`.

Out of scope: detecting renames by content, and having `jp rfd rename` update
reviews directly.
The review engine does not guess rename targets, and special-casing `jp rfd`
would leave wiki, ticket, and manual moves unhandled.

## Tasks

- [x] Add `Rename`, `Renamed`, `RenameRequest`, and `resolve_path` to
      `jp-review-api`, and add `renames` and `missing` to detail responses.
- [x] Add `Review::rename` and `Review::resolve_path`, with a test verifying
      that no stored path retains the old name.
- [x] Resolve former paths in `paths::tracked` and the HTTP API.
- [x] Add `jp review rename`, the `review_rename` tool, and `POST
      /api/reviews/{id}/renames`.
- [x] List renamed files in pass and delegated review messages.
- [x] Report missing tracked files in `jp review show`, in pass summaries, and
      in the browser UI, with instructions to record a rename.
- [x] Instruct the assistant in `review.toml` to call `review_rename` after
      moving a tracked file.
- [x] Note the change in [RFD 136].

[RFD 136]: ../rfd/136-review-engine-for-workspace-files.md
