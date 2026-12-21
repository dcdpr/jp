# Show attached resources in `jp c print` and the web UI

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-18
- **Label**: client=cli
- **Label**: client=web
- **Label**: package=jp-serve-web
- **Label**: package=jp_cli
- **Label**: relevant-rfd=065
- **Label**: type=enhancement

A chat request holds the resources attached with it (T-24t2b2p):
`ChatRequest::resources` in memory, and `resource` blocks after the `text` block
of `content` in `events.json`.
`jp conversation print` and the web UI show the message text only, so a message
with attachments looks the same as one without.
Nothing shows which files, pages, or command outputs the assistant was given
with that message.

List the attached resources on each user message, one line per resource: its
`name`, or its `uri` when it has no name, and its MIME type when it has one.
The content of a resource is not shown.

## `jp conversation print`

`TurnView::render_user_request` (`jp_cli::render::turn_view`) writes the role
header and `req.content`, and does not read `req.resources`.
`TurnRenderer` calls it for every stored request, which is how `print` reaches
it.

`jp query` echoes a request through the same method before the turn starts
(`cmd/query.rs`).
Attachments are resolved after that echo, in `TurnInputs::collect`, so the echo
cannot list what the turn attaches.
Under `--replay` the echoed request still holds the resources of the turn it
replaces, which are dropped and resolved again afterwards.
The echo keeps showing the message only.

## Web UI

`render::render_events` (`jp-serve-web`) reads the message through
`request_text` and ignores the remaining blocks.
`read_events` delivers those blocks with their text decoded: each has
`resource.uri`, and optionally `resource.name`, `resource.mimeType`, and either
`resource.text` or a base64 `resource.blob`.

- [ ] List the resources of each request in `jp conversation print`, and leave
      the `jp query` echo as it is
- [ ] List the resources of each request in the web UI
- [ ] Test, in both, a request with a text and a binary resource, and a request
      with none

The macOS app shows the message text only as well: `DisplayEvent::UserMessage`
in `jp_ffi::display` has no field for resources.
It is not part of this ticket.
