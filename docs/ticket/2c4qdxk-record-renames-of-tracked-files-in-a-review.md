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
Moving a tracked file, as `jp rfd rename` does when an RFD is retitled, leaves
the review without the file: the next version records the old path as absent,
the new path is tracked nowhere, and the browser UI shows `<path> is absent from
version N.` with no way forward.
[RFD 136] documents this ("Renames are not followed").

The review engine has no operation that tells it a tracked file moved.
This ticket adds one.

## Design

A review's paths are names, and a rename is a recorded operation on them.

- **Rename in the model.** `Review::rename` replaces the old path with the new
  one everywhere `review.json` stores a path (`paths`, the keys of each
  version's `files`, every anchor, and the keys of `read_until`), records the
  working tree as a new version, and appends a `Rename` (`from`, `to`, that
  version, who, when) to a new `renames` list.
  Every stored path is still in `paths` afterward, so readers, wire types, and
  views keep working unchanged.
  Versions recorded before the rename read under the new name.
- **It records a move, and does not make one.** The file is already at its new
  path, moved by `jp rfd rename`, `git mv`, or an editor.
  The rename is refused while the old path still exists, when the new path is no
  file in the workspace, or when the review tracks the new path already.
- **Former names still resolve.** A path a tracked file once had names that file
  in `--at`, tool arguments, and API requests, so a pass that read the old name
  and a browser tab opened on it keep working.
- **A missing file says how to recover.** Snapshots keep recording an absent
  file, so a pass always records its outcome.
  The detail reply lists the tracked files missing from the working tree, the
  browser UI offers to record the new path, and `jp review show` and the end of
  a pass print the command.
- **Passes and delegated reviews are told.** A message that carries changes
  since an earlier run lists the files renamed since, under `## Renamed files`.

Not in scope: detecting renames by content, and `jp rfd rename` updating reviews
itself.
The review engine never guesses what a file became, and a rename-aware RFD
plugin would leave wiki, ticket, and manual moves unhandled.

## Tasks

- [x] Add `Rename`, `Renamed`, `RenameRequest`, and `current_name` to
      `jp-review-api`, and `renames` and `missing` to the detail answers.
- [x] Add `Review::rename` and `Review::current`, with a test that no stored
      path keeps the old name.
- [x] Resolve former names in `paths::tracked` and the HTTP API.
- [x] Add `jp review rename`, the `review_rename` tool, and `POST
      /api/reviews/{id}/renames`.
- [x] List renamed files in pass and delegated review messages.
- [x] Report missing tracked files in `jp review show`, at the end of a pass,
      and in the browser UI, with the way to record a rename.
- [x] Tell the assistant in `review.toml` to call `review_rename` after moving a
      tracked file.
- [x] Note the change in [RFD 136].

[RFD 136]: ../rfd/136-review-engine-for-workspace-files.md
