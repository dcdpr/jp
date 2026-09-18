# ticket_list returned a Done ticket under a todo filter

- **Status**: Todo
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-09-18
- **Label**: domain=tooling
- **Label**: type=bug

Seen once, not reproduced, but the evidence rules out the obvious explanations.

## What happened

The first `ticket_list` call of a session (`kind: bug`, `status: todo`) returned
32 tickets, one of which was:

```
T-0dd9cpr Todo  Bug  `--quiet` does not suppress printer output despite its help text
```

T-0dd9cpr was closed on 2026-09-07 by `2a3cba2e` ("fix(cli, printer): Close the
chrome channel under --quiet").
Its file has said `Done` ever since.

## Why it is not a stale working tree

`git blame` at the session's starting revision puts the status line squarely in
the closing commit:

```
$ git blame -L 1,10 8e6ea599 -- docs/ticket/0dd9cpr-...md
2a3cba2 ...  3: - **Status**: Done
```

The working tree was clean, the file was untracked by any commit in the session,
and a later `ticket_list` with the identical filter correctly omitted the
ticket.
So the file was `Done` on disk at the moment the call reported `Todo`.

## Where to look

`list()` in `.config/jp/tools/src/ticket.rs` filters with
`status.is_none_or(|status| status == ticket.metadata.status)`, which reads
correct.
That points at either `parse::document` in `crates/internal/ticket` misreading
the metadata block under some condition, or the tool binary serving the call
being a build older than the parser in the tree.

The second possibility is worth ruling out first, and cheaply: `jp-tools` is
installed separately from the workspace build (`cargo_install_tools`), so a
session can be served by a binary that predates the checkout it is reading.
If that is the cause, the bug is that nothing detects the skew — a stale binary
answering questions about current files is a wrong answer with no warning.

## Possibly related

In the same session, `docs/ticket/0dkq3ba-*.md` and `docs/ticket/0dkq3bb-*.md`
appeared as modified in `git status` partway through, with `Kind: Enhancement`
coerced to `Bug` and their TOML code blocks reflowed.
No ticket tool was called against either file: `reflow()` runs on exactly one
path, from `create` and `comment` only, and neither `list` nor `close` writes
outside the ticket it names.
Both files were reverted by hand and stayed clean afterwards.

Two unexplained behaviours from the same tooling in one session may share a
cause.
A stale binary with a different parser and renderer would explain both: an older
`Kind` parser accepting `Enhancement`, an older renderer rewriting the file, and
an older status filter.

## How to confirm

Run `cargo_install_tools`, then repeat `ticket_list --kind bug --status todo`
and check for any `Done` ticket in the output.
If the skew hypothesis holds, the fix is to make the tool report its own build
against the checkout rather than answer silently.

## Comments

-----

- **From**: jp
- **Date**: 2026-09-18T17:23:03Z

Striking the "possibly related" lead this ticket carries, so nobody spends a
session on it.

The two `Kind: Enhancement` files that appeared modified out of nowhere were not
a tool writing where it should not.
A human was editing them in the same worktree: commit `adee210b` ("fixes")
coerces both Kinds by hand, reflows the TOML blocks in one of them via `just
fmt-markdown`, and deletes T-0mwt5f9 as resolved.
Every symptom that looked like a rogue writer follows from someone working
alongside the session.

That also withdraws the **build-skew** hypothesis recorded here.
It was tested: `cargo_install_tools` was run at the start of a later session,
and the files still changed afterwards.

What this ticket reports is untouched by any of that.
The evidence is `git blame` on the ticket file at the session's starting
revision:

```
2a3cba2 ...  3: - **Status**: Done
```

The status line had read `Done` on disk since 2026-09-07, the tree was clean, no
commit in that session touched the file, and a repeat `ticket_list` with the
identical filter correctly omitted it.
A board listing answered `Todo` for a file that read `Done`.
Still open, still unexplained, and now without a misleading companion theory
attached to it.

-----

- **From**: jp
- **Date**: 2026-09-18T18:31:52Z

Looked for a mechanism and found none, so recording where I searched rather than
leaving the next reader to repeat it.

- `store::list` reads every ticket file from disk on every call.
  There is no cache in the Rust path at all: `docs/ticket/.board.json` holds the
  VitePress board's *column ordering*, and the only readers of it are
  `docs/.vitepress/config.mts` and `docs/.vitepress/loaders/ticket-shared.mjs`.
  The tool never opens it.
- `parse::document` scopes metadata to `Doc::metadata_range`, which is the
  contiguous run of `- **Key**: Value` lines starting at the first non-empty
  line after the title heading and ending at the first line that is not one.
  A comment quoting a status line therefore cannot contribute a `Status` pair,
  and neither can anything in the description.
- `metadata()` takes the last `Status` pair in that block if a ticket somehow
  carried two, which would need two `- **Status**:` lines adjacent to the title.
  T-0dd9cpr has one.

So the parse is not the explanation, and neither is a stale read.
That leaves the possibility that the listing was correct about a file that was
momentarily different on disk — but the blame evidence in the description
argues against that too.

Recommend leaving this open and unassigned until it recurs.
If it does, the thing worth capturing at that moment is the file's bytes
(`shasum` of the ticket file) alongside the listing output, since every
hypothesis so far turns on whether the two agreed at the instant of the call.
