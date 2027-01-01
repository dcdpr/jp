# Add a sidebar of changed files to the review UI

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: client=web
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: package=jp-review-ui
- **Label**: relevant-rfd=140
- **Label**: type=feature
- **Parent**: T-2ah7rfk

Multi-file reviews currently switch files through a dropdown in the top bar.
A branch can change dozens of files, and the reviewer needs to see which files
changed, the status of each file, and where open comments live.

Per-file change status (added, modified, renamed, deleted) depends on T-2ah828r.
The sidebar itself can be built earlier for multi-file explicit reviews.

## Proposal

A sidebar on the left lists the files in the review as a tree.

- **File entries.** Each file shows its status (added, modified, renamed, or
  deleted) and the count of unresolved comments and proposals.
  A renamed file appears at its new path and displays its old path.
- **Collapsible directories.** Directories can be collapsed, and single-child
  directory chains compact into one path segment (for example,
  `crates/plugins/command/review`).
- **Generated files.** Dim generated files in the tree.
- **Toggle visibility.** Allow hiding the sidebar and persist the preference in
  the browser.
- **When shown.** Show the sidebar for change-set reviews and any multi-file
  review.
  Single-file reviews keep their current layout.
- **Narrow screens.** On narrow screens, open the file tree as a sheet from the
  top bar instead of the dropdown.
- **Keyboard navigation.** Add shortcuts to jump to the previous and next file.

## To decide

On wide screens, the Markdown document outline already occupies the left column.
Decide whether the outline nests under the active file in the tree or moves to
another position when the sidebar is visible.

The source explorer (T-1b7e229) has a file tree in Vue.
The review UI is Rust, so the component cannot be shared, but the two should
look and behave the same.

## Tasks

- [ ] Decide where the Markdown outline sits when the sidebar is visible
- [ ] Expose file status and comment counts in the API
- [ ] Build the file tree with collapsible directories and a sidebar visibility
      toggle
- [ ] Replace the top-bar dropdown with a file-tree sheet on narrow screens
- [ ] Add previous-file and next-file keyboard shortcuts
- [ ] Update RFD 140
