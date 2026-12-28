# Delegated Review

- **Status**: Done
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-12-28
- **Label**: tracking-rfd=150
- **Label**: type=tracking

Tracking ticket for [RFD 150].

## Implementation plan

- [x] **Build delegated reviews into the engine and CLI**: Adds delegated
      reviews and proposals to the model and store, the `proposed` and
      `dismissed` statuses, and refusing a pass while proposals are pending.
      Also adds `jp review delegate`/`endorse`/`refer`/`dismiss`, the
      `review_propose`, `review_show`, and `review_diff` tools, and
      `delegate.toml` in `jp review init`, so the whole loop works from the
      terminal.
- [x] **Add server endpoints for delegated reviews**: Adds the delegation and
      proposal HTTP endpoints, `kind` on `running`, and configured profiles in
      the review detail.
      Delegated reviews are stopped and shut down the same way passes are.
- [x] **Build the browser UI for delegated reviews**: Adds **Review with…** and
      its composer, the running state and disabled buttons, proposal highlights
      and cards with Endorse, Refer, and Dismiss with notes, the bulk actions,
      and the reason **Send** is disabled.
- [x] **Configure an RFD review profile for this workspace**: Adds an `rfd`
      profile to `.jp/config.toml` with a reviewer persona that files findings
      as proposals.
      Rewriting `just rfd-review` on top of it is tracked in T-1r5ydxf.

[RFD 150]: ../rfd/150-delegated-review.md
