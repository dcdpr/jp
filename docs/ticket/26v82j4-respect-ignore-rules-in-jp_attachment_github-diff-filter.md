# Respect .ignore rules in jp_attachment_github diff filter

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-22
- **Label**: domain=tooling
- **Label**: package=jp_attachment_github
- **Label**: type=enhancement

`jp_attachment_github` currently filters `gh:pull/<N>/diff` using a hardcoded
`DEFAULT_EXCLUDES` list (`**/*.snap`, `**/snapshots/**`, `**/fixtures/**`,
lockfiles, `**/*.min.js`) plus optional `?exclude=...` query parameters.

Unlike the local `fs_*` and `git_*` tools, it does not read the workspace
`.ignore` file, so `.ignore`-excluded paths (such as `.jp/conversations/` or
generated assets) still appear in attached PR diffs unless excluded manually.

Update `jp_attachment_github` diff filtering to apply the workspace `.ignore`
rules consistently with the local tools, while keeping `?exclude=` and
`?no_defaults=true` overrides working as expected.
