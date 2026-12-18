# Scroll to the passage a reply's link names

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-18
- **Label**: client=web
- **Label**: package=jp-review-ui
- **Label**: type=enhancement

Under a reply in the review UI, "Changed in docs/b.md, line 3" (a change in
another file) and "Refers to docs/a.md, line 200" (a referenced passage) link to
the file and version only: `card::site_route` builds a `Route::Review` with no
position, so following a link opens the file at the top, and clicking a link to
the currently displayed file and version does nothing (`Nav::go_to_heading`
returns early when the route is unchanged).

Following either link should scroll the passage into view and highlight it, the
way picking a comment scrolls to its passage: resolve the link's projected byte
range in the rendered file and call `dom::scroll_to`, including when the target
file and version are already displayed.

Raised in review of #1487.
