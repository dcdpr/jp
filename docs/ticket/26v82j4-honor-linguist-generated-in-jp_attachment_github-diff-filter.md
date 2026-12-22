# Honor linguist-generated in jp_attachment_github diff filter

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-22
- **Label**: domain=tooling
- **Label**: package=jp_attachment_github
- **Label**: type=enhancement

`gh:pull/<N>/diff` filters files with a hardcoded `DEFAULT_EXCLUDES` list in
`crates/jp_attachment_github/src/lib.rs` (`**/*.snap`, `**/snapshots/**`,
`**/fixtures/**`, lockfiles, `**/*.min.js`), plus any `?exclude=` patterns.

The local `git_*` tools fold every path marked `linguist-generated` in
`.gitattributes` instead (`.config/jp/tools/src/git/attributes.rs`), and GitHub
collapses the same files in its own pull request view.
The two lists drift.
A path marked `linguist-generated` but missing from `DEFAULT_EXCLUDES`, such as
`docs/.vitepress/jp-vite/**`, appears in the attachment but not in `git_diff`.

Filter the attached diff by `linguist-generated`, read from the `.gitattributes`
file at the pull request head, so the attachment shows the same files as
`git_diff`.
Keep `?exclude=` adding patterns and `?no_defaults=true` disabling the built-in
filter, and decide whether `DEFAULT_EXCLUDES` stays as a fallback for
repositories without a `.gitattributes` file.
