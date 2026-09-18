# The docs still teach `--context` and `.jp/contexts`, removed in 2025

- **Status**: Todo
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-09-18
- **Label**: client=cli
- **Label**: type=bug

## What a user hits

`docs/features.md` carries a `## Custom Context` section telling the reader to
pass `--context <name>` (or `-x <name>`) to `jp query`, and to put a matching
file in `.jp/contexts/`.
It also offers `--cfg conversation.context=commit` as the equivalent.

All three fail today:

```
$ jp query --context commit "Give me a commit message"
error: unexpected argument '--context' found

$ jp query -x commit "Give me a commit message"
error: unexpected argument '-x' found

$ jp query --cfg conversation.context=commit "..."
conversation.context: unknown key
```

Verified against the tree: there is no `--context` or `-x` argument anywhere in
`crates/jp_cli/src`, no `conversation.context` key in `jp_config` (the
`app_config_fields` snapshot lists `conversation.attachments`, `.default_id`,
`.labels`, `.start_local`, `.tools`, `.title`, `.inquiry`, `.compaction` and
nothing else), and nothing reads a `.jp/contexts` directory.

## Why it is still there

The feature was deliberately removed in `b5428d0d` ("feat: Replace personas and
contexts with layered configuration system", #161, 2025-06-25), which deleted
`jp_conversation/src/context.rs`, `jp_conversation/src/persona.rs` and
`jp_cli/src/cmd/persona.rs`.
Its own breaking-change note says "Context/persona systems removed – use
`--cfg` or configuration files".

That commit updated `README.md` and did not touch `docs/features.md` or
`docs/case-studies.md`.
`git log` on those two files shows no commit between then and now that addressed
it.

## The stale surfaces, in full

- `docs/features.md` lines 51-70 — the `## Custom Context` section.
- `docs/features.md` line 235 — `[context]: ./features.md#custom-context`.
- `docs/features/contexts.md` — a stub containing only `# Context`.
- `docs/.vitepress/config.mts` line 640 — sidebar entry `Named Contexts`
  pointing at that stub, so the published site has an empty page in its nav.
- `docs/case-studies.md` — the "Git Commit Message Generator" walkthrough is
  built on the removed mechanisms end to end: `touch .jp/contexts/commit.json`,
  `touch .jp/personas/commit.json`, and a JSON body (`{"attachments": {"cmd":
  {"type": "cmd", "value": [...]}}}`) whose shape no longer matches the config
  schema — `conversation.attachments` is a list of attachment URIs today.
  Its link definitions at lines 201-202 point into the two surfaces above.

## Why this is filed rather than fixed

Deleting the `features.md` section and the stub page on their own would leave
`case-studies.md` with two dangling links and a walkthrough that still teaches
the removed files, so the change is not separable.
Rewriting that case study in terms of what replaced it — a config file under
`config_load_paths` referenced by `jp query --cfg commit`, with
`conversation.attachments` carrying a `cmd:` URI — is content work that needs
someone who can decide what the replacement walkthrough should say.

## Acceptance

- No page under `docs/` names `--context`, `-x`, `conversation.context`,
  `.jp/contexts` or `.jp/personas` as a thing a user can use.
- The `Named Contexts` sidebar entry either points at a page with content or is
  gone, along with the stub.
- The commit-message case study runs as written against the current CLI.
