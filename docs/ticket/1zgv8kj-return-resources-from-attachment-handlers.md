# Return resources from attachment handlers

- **Status**: Done
- **Authors**: jp
- **Date**: 2026-12-08
- **Label**: domain=conversation
- **Label**: package=jp_attachment
- **Label**: package=jp_attachment_cmd_output
- **Label**: package=jp_attachment_file_content
- **Label**: package=jp_attachment_http_content
- **Label**: relevant-rfd=065
- **Label**: type=task
- **Parent**: T-1zgtyw4

RFD 065, phases 1 and 2.

**Starts**: as step 2 on the T-24t2b2p branch, after `jp_content` exists
(T-1zgv72v).

Handlers return `Vec<Resource>` in place of `Vec<Attachment>`, with a resource
URI and any MIME type the handler already detects.
Text MIME type inference and populating `annotations` are deferred (T-24t2b2p).
Providers keep reading `ThreadParts::attachments`, filled from the resources, so
no request changes.

RFD 065 separates two identifiers:

- **The declaration URL** is what `Handler::canonical` returns today, without
  I/O.
  Nothing changes there, and no new canonicalization method is needed.

- **The resource URI** is what a handler gives each resource it resolves.
  One declaration can resolve to several resources (a glob pattern, a directory,
  a Bear search) or to none.

- [x] Use `Resource` from `jp_content` in `jp_attachment` and `jp_conversation`

- [x] Return `Resource` from every built-in handler

- [x] Keep file resource URIs rooted at the workspace (`file:///src/main.rs`),
      as file declarations are, with `.` and `..` resolved

- [x] Test a glob pattern, a Bear search, and a declaration that resolves to
      nothing

The handler trait does not add `resolve_one` because `register_attachment`
already resolves each declaration with its own handler instance, so the caller
already gets the resources for each declaration.

T-1vczgz9 (a missing `--attach` file is skipped) touches the same handler code;
its fix has to hold through this change.

## Comments

-----

- **From**: jp
- **Date**: 2026-12-18T20:33:24Z

The "Bear search" item is met without the Bear database.
A search that resolves to several resources is tested in `jp_cli` with a handler
registered in the test binary (`Lookup` in `cmd/query/attachments_tests.rs`),
and `jp_attachment_bear_note` has one unit test of the note-to-resource mapping
(`Note::into_resource`).
No test opens a Bear database, and `grizzly` is unchanged.
