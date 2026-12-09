# A missing --attach file is skipped without an error

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-30
- **Label**: client=cli
- **Label**: package=jp_attachment_file_content
- **Label**: package=jp_cli
- **Label**: relevant-rfd=065
- **Label**: type=bug

`jp query --attach typo.png`, where the file does not exist, sends the query
without the attachment.
The only sign is a `warn!` log line.

Read from source on 2026-11-30, and not reproduced:

- `register_attachment` (`crates/jp_cli/src/cmd/attachment.rs`) calls the
  handler's `add` and then its `get`, and returns whatever `get` returns.
- `FileContent::add` (`crates/jp_attachment_file_content/src/lib.rs`) checks a
  concrete path's size only when `path.is_file()`, so a path that does not exist
  passes.
- `FileContent::get` builds each attachment with `build_attachment`, which
  returns `None` after a `warn!` when the file cannot be read ("Failed to read
  attachment for type detection."), and `get` returns `Ok` with what is left.

The same path skips a named file that is outside the working directory or that
cannot be read.

`add` already states the intent for size: "For concrete file paths (no globs),
validate size upfront so the user gets an immediate error rather than a silent
skip at query time."
A file named directly that cannot be read is the same case.
A file that a directory or a glob pattern matched can still be skipped.

- [ ] Add a test: a concrete path that does not exist is an error from
      `register_attachment`
- [ ] Make a concrete path that is missing, unreadable, or outside the working
      directory an error, and keep the skip for files a pattern matched

RFD 148 makes a named image that fails its format check the same kind of error,
and RFD 065 Phase 2 rewrites the handler's return type; the fix has to hold
through both.
