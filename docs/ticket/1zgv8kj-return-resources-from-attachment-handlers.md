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

**Starts**: after `jp_content` exists (RFD 142 phase 1).

Handlers return `Vec<Resource>` in place of `Vec<Attachment>`, with a canonical
URI and a MIME type.
Providers keep reading `ThreadParts::attachments`, filled from the resources, so
no request changes.

- [ ] Use `Resource` from `jp_content` in `jp_attachment` and `jp_conversation`
- [ ] Return `Resource` from every built-in handler
- [ ] Add `canonicalize`: a declaration's canonical URI without reading content,
      starting a process, or using the network
- [ ] Resolve only the declarations a caller names (`resolve_one`)
- [ ] Test canonical file URIs: relative paths, `.` and `..`, symlinks

T-1vczgz9 (a missing `--attach` file is skipped) touches the same handler code;
its fix has to hold through this change.
