# Scroll to the passage a reply's link names

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-18
- **Label**: client=web
- **Label**: package=jp-review-ui
- **Label**: type=enhancement

Under a reply in the review UI, "Changed in docs/b.md, line 3" (a change in
another file) and "Refers to docs/a.md, line 200" (a passage the reply refers
to) link to the file and version only: `card::site_route` builds a
`Route::Review` with no position, so following one opens the file at its top,
and following one to the file and version already shown does nothing
(`Nav::go_to_heading` returns when the route is unchanged).

Following either link should bring the passage into view and mark it, the way
picking a comment scrolls to its passage: place the link's projected bytes in
the rendered file and call `dom::scroll_to` with that range, also when the page
already shows that file and version.

Raised in review of #1487.
