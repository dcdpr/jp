# Add a code review profile and retire the PR recipes

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=tooling
- **Label**: package=jp-review
- **Label**: relevant-rfd=150
- **Label**: type=task
- **Parent**: T-2ah7rfk

The only delegated review profile in this workspace is `rfd`.
Code reviews need a dedicated `code` profile, after which `just pr-review` and
`just pr-triage` can be removed.

Depends on the other tickets under T-2ah7rfk.
The profile itself can be written and tested once T-2ah8378 has landed.

## Proposal

- **The `code` profile.** Reuse the evaluation criteria, severity labels, and
  knowledge files from `skill/pr-review`, dropping the GitHub tools and the
  instructions about line numbers and pending reviews.
  Keep the default model from `personas/pr-reviewer`.
- **Severity labels.** Each proposal starts with `blocking:`, `nit:`,
  `theoretical:`, or `question:`.
  `delegate.toml` already instructs delegates to prefix findings when a persona
  defines severity buckets.
- **Triage rules.** `skill/review` defines how the assistant answers review
  comments, and `knowledge/triage` defines the workspace rules for deciding when
  a finding is worth fixing.
  Run code-review passes with both loaded.
- **Starting reviews from dev conversations.** Conversations that write code
  need `skill/review` loaded to call `review_start`.
  Add `skill/review` to `personas/dev` and other coding personas, or load it via
  `--cfg` if the extra prompt size is too large.

## Retiring the recipes

Review a few real branches with both workflows and compare the findings before
removing anything.
Then remove `pr-review`, `pr-triage`, `pr-gc`, and the personas and skills used
exclusively by those recipes.

The recipes only used GitHub to store review comments between the two steps.
The pending review was never submitted, so nothing published is lost.

`dash` counts review threads on GitHub, so its review column stays empty after
this.
Updating `dash` to read `jp review ls` instead is separate follow-up work.

## Tasks

- [ ] Add the `code` delegated review profile alongside `rfd`
- [ ] Load `knowledge/triage` for code-review passes
- [ ] Make `review_start` available in coding conversations
- [ ] Test on a few real branches and refine the profile instructions
- [ ] Remove the unused PR recipes, personas, and skills
