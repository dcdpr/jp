# Run passes in the checkout that owns the review

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=plugins
- **Label**: package=jp-review
- **Label**: relevant-rfd=114
- **Label**: relevant-rfd=136
- **Label**: type=feature

One `jp review serve` shows reviews across every checkout of a workspace
(T-1sndsgh), but it can only run passes and delegated reviews in the checkout
where it was started.

Depends on T-1sndsgh, which records the root key for each review, and uses the
per-turn root targeting from T-2agtq0f.

## Proposal

Every pass and delegated review includes the review root key in its `query`
request, so the host runs the turn in that checkout with its files, config, and
tools.

- **Server and CLI.** Both `jp review serve` and the CLI (`jp review submit` and
  `jp review delegate`) pass the review root key, so commands work from any
  checkout.
- **Run options.** Options that affect a run (`cfg`, `assistant`, `max_chars`,
  and delegate profiles) are read from the review checkout via `read_config`,
  because a branch can change them.
  The profiles listed in the browser come from that checkout as well.
  `dir`, `bind`, and `port` remain local to the server checkout.
- **Snapshot options.** Options that decide what a version holds (`comparisons`,
  `generated`, and `base`) are read from the review checkout the same way.
  Until then, a command or server in another checkout refuses to snapshot a
  comparison review (T-1sndsgh), because it would run its own definition of the
  comparison.
  It snapshots a named-file review with its own `generated` patterns, which can
  record a version that differs only in which files are marked generated, and
  `POST /api/reviews` runs its own `base` command in the checkout picked.
- **Interrupts and shutdown.** Stopping a run and shutting down are unchanged,
  because an interrupt targets the conversation regardless of which checkout
  runs the turn.
- **Removed checkouts.** If the checkout no longer exists, the run is rejected
  with an error naming the checkout directory.
- **Host errors.** Some errors from the host contain the path of the checkout,
  such as `failed to open root at ...`.
  A failed pass stores the error in `review.json`, so replace the path with the
  directory name first.
- **New conversations.** Sending a pass to a conversation that was created after
  the server started fails until T-2akyhfy is fixed.

Reviews in different checkouts run concurrently, just as multiple reviews in the
same checkout do.

## Tasks

- [ ] Send the review root key with every pass and delegated review
- [ ] Read run options and delegate profiles from the review checkout
- [ ] Read `comparisons`, `generated`, and `base` from the review checkout, and
      remove the refusal to snapshot a comparison review of another checkout
- [ ] Enable **Send** and **Review with** in the browser for every checkout, and
      remove the cross-checkout rejection in `submit` and `delegate`
- [ ] Keep checkout paths from host errors out of `review.json` and the browser
- [ ] Test two reviews in different checkouts running concurrently, each editing
      only its own files
- [ ] Document cross-checkout passes in RFD 136
