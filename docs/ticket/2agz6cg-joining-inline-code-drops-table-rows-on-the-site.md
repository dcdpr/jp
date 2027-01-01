# Joining inline code drops table rows on the site

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=tooling
- **Label**: package=jp-vite
- **Label**: type=bug

`join-inline-code.mjs` merges two Markdown table rows into one line when a
backtick on the first row pairs with a backtick on the second row. markdown-it
then parses the merged line as a single row and discards cells past the table
column count, dropping content from the second row.

Found during T-25sh4wz: diffing every document against `md-html` revealed 6
dropped table rows and 13 dropped cells across three RFDs.

## Observed behavior

RFD 075 maps `AccessPolicy` fields to Landlock flags in a 9-line table:

```md
| `FsRule { read: true }`   | `AccessFs::ReadFile                  |
| `FsRule { create: true }` | `AccessFs::MakeDir                   |
|                           | ...`                                 |
| `FsRule { update: true }` | `AccessFs::WriteFile                 |
|                           | ...`                                 |
| `FsRule { delete: true }` | `AccessFs::RemoveFile                |
|                           | AccessFs::RemoveDir`                 |
| `NetRule` (any allow)     | `AccessNet::ConnectTcp` + port rules |
|                           | (kernel 6.7+)                        |
```

`just build-docs` renders only 5 rows, omitting `create`, `update`, `delete`,
and `NetRule`:

```txt
FsRule { read: true } | `AccessFs::ReadFile
                      | ...`
                      | ...`
                      | AccessFs::RemoveDir`
                      | (kernel 6.7+)
```

RFD 027 (the `Shutdown` row in the client message table) and RFD 055 (the
`Excluded` row in the membership table) each drop one row the same way.

## Cause

Those tables wrap wide cells onto continuation lines to keep Markdown source
readable, which places a code span's opening backtick on one row and its closing
backtick on the next.

`collapseInlineBackticks` pairs each backtick run with the next same-length run
before a blank line and replaces intervening line breaks with spaces unless
`spansBlockSyntax` detects a blockquote, heading, or list marker.
Table row boundaries are not checked.

In RFD 075, the opening backtick of `` `AccessFs::ReadFile `` has no closing
backtick on its line, so it pairs with the opening backtick of `` `FsRule {
create: true }` `` on the next line and merges both rows.
Every subsequent backtick shifts by one, merging three more pairs of rows.

## Scope

This ticket prevents dropped content.
With the fix applied, wrapped cells render as standard GFM (two rows with
literal backticks in each half of a split code span).
Merging wrapped continuation rows into single rows is tracked in T-2ah1atn.

- [ ] Prevent `join-inline-code.mjs` from merging across table row starts, with
      a regression test in `js-tests/` covering the table above
