# Make relative file paths in markdown links clickable

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: client=cli
- **Label**: package=jp_md
- **Label**: relevant-rfd=084
- **Label**: type=enhancement

A markdown link whose destination has no URL scheme, such as `[the
parser](src/lib.rs)`, is never an OSC 8 hyperlink (T-1xfj8xa): the terminal has
nothing it can open.
Rewriting the destination to a `file://` URI would make it clickable.

## What the rewrite needs

- **An absolute path.** `file://src/lib.rs` names a host called `src`.
  The URI has to be `file://<host>/<absolute path>`.
- **A base directory.** An assistant usually writes paths relative to the
  workspace root, not the directory `jp` was started in.
  The base has to be chosen, and the renderer has to receive it.
  `jp_md` does no I/O and does not know the workspace.
- **The hostname.** The OSC 8 spec asks for the `gethostname()` value in the
  host part, so a terminal connected over `ssh` refuses to open a local file of
  the same name.
  `file:///path` with an empty host also counts as local.
- **Only paths that exist?** Linking a path the model invented gives a dead
  link.
  Checking that the file exists is I/O, so it belongs in `jp_cli` and not in
  `jp_md`.
- **Line suffixes.** `src/lib.rs:42` and `src/lib.rs#L42` are common in model
  output.
  Each terminal opens `file://` links in its own way, and the URI has no
  standard line anchor.

The rewrite changes only the hyperlink target.
The printed destination stays as written.
