# Return resources from attachment handlers

- **Status**: Todo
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

**Starts**: as step 2 of T-24t2b2p, in that ticket's branch, after `jp_content`
exists (T-1zgv72v).

Handlers return `Vec<Resource>` in place of `Vec<Attachment>`, with a resource
URI, and with the MIME type where a handler detects one today.
Inferring a MIME type for text and filling `annotations` are left for later
(T-24t2b2p).
Providers keep reading `ThreadParts::attachments`, filled from the resources, so
no request changes.

RFD 065 separates two identifiers:

- **The declaration URL** is what `Handler::canonical` returns today, without
  I/O.
  Nothing changes there, and no new canonicalization method is needed.

- **The resource URI** is what a handler gives each resource it resolves.
  One declaration can resolve to several resources (a glob pattern, a directory,
  a Bear search) or to none.

- [ ] Use `Resource` from `jp_content` in `jp_attachment` and `jp_conversation`

- [ ] Return `Resource` from every built-in handler

- [ ] Keep file resource URIs rooted at the workspace (`file:///src/main.rs`),
      as file declarations are, with `.` and `..` resolved

- [ ] Test a glob pattern, a Bear search, and a declaration that resolves to
      nothing

The handler trait gains no `resolve_one`: `register_attachment` already resolves
one declaration with its own handler instance, which gives the caller the
resources of each declaration.

T-1vczgz9 (a missing `--attach` file is skipped) touches the same handler code;
its fix has to hold through this change.
