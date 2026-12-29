# Serve site write endpoints from jp vite serve

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=tooling
- **Label**: package=jp-vite
- **Label**: relevant-rfd=116
- **Label**: type=task
- **Parent**: T-2akerpx

`site/jp-vite/middleware.mjs` attaches five write endpoints to Vite's dev
server: `/__rfd-priority`, `/__ticket-board`, `/__ticket`, `/__wiki`, and
`/__rfd-tickets`.
Each endpoint spawns `jp` with site directories pinned, except
`/__rfd-priority`, which writes the priority file directly.

`jp vite serve` is already written in Rust and launches Vite.
Serve these five endpoints from `jp vite serve` (calling document crates
directly where appropriate) so no request handling remains in JavaScript.

## Open questions

- **Request routing.** The browser talks to Vite's port.
  Decide whether `jp vite serve` listens in front of Vite as a reverse proxy or
  Vite proxies the five paths to `jp vite serve`.
  T-1r71cfg's second question covers the same choice for the review server.

- **Origin checks.** T-1n013mt notes that the dev server currently accepts
  cross-origin write requests.
  Reuse `jp_plugin::origin` from the review server when moving these endpoints.

- **Plugin boundary.** `jp-vite` currently verifies that `jp rfd`, `jp ticket`,
  and `jp wiki` report a matching site revision and invokes them as
  subprocesses.
  Calling their crates directly changes that coupling.

- [ ] Decide request routing alongside T-1r71cfg

- [ ] Serve all five endpoints from Rust with origin validation

- [ ] Remove `middleware.mjs`
