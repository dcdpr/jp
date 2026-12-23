# Define named config blocks loadable with --cfg

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-15
- **Label**: package=jp_cli
- **Label**: package=jp_config
- **Label**: relevant-rfd=035
- **Label**: relevant-rfd=079
- **Label**: type=pre-rfd

Let one config file hold several named configurations, each loadable with
`--cfg` as if it were a file of its own.

## Problem

Currently, each named configuration lives in its own file: `jp -c
alias/opus-high` loads `alias/opus-high.toml` from the config load paths ([RFD
035]).
A set of small, related configurations, such as several model and reasoning
combinations, requires a separate file for each one.

The alternative is to model each such set inside the configuration tree: a model
alias that also carries reasoning, a `conversation.templates.<name>` map, and so
on.
Each of those rebuilds the file-based loading system as a config field, one
feature at a time.

## Proposal

A config file can declare blocks, each holding an application config under a
name:

```toml
# alias.toml
[config.blocks.opus-high.assistant.model]
id = "anthropic/claude-opus-5-5"
parameters.reasoning = "high"

[config.blocks.haiku-fast.assistant.model]
id = "anthropic/claude-haiku-5-5"
parameters.reasoning = "off"
```

`jp -c alias/opus-high` looks for `alias/opus-high.toml` as it does now, and
also for `alias.toml` declaring a block named `opus-high`.
The block applies exactly as that file would.

This models the file loading system in the config tree once, at the root,
instead of in every feature that wants named variants.

## Design considerations

- **Namespace.** Blocks need a key of their own, such as `config.blocks`.
  `config.<name>` would collide with `config.unknown_fields` and any future run
  setting, and a block named `extends` would be ambiguous.
- **Never stored in a conversation.** A block is a virtual config file, so its
  definition belongs with the other load-time-only fields (see the D35 revision
  this ticket feeds into).
  Only the values applied by a `--cfg` selection reach the run, as with a file.
- **Precedence between a file and a block.** When `alias/opus-high.toml` and a
  block `opus-high` in `alias.toml` both exist, decide which applies, or in what
  order both merge.
  [RFD 035] merges every match across roots in precedence order; blocks need a
  defined place in that order.
- **Nesting.** Decide whether a block may declare `extends` or nested blocks,
  and what relative paths inside a block resolve against.
- **Listing and completion.** `jp config` listings and the plugin `list_configs`
  request report segments by file; blocks need to appear there too.
- **Unknown keys.** Keys inside a block are checked against the `AppConfig`
  schema like keys in a config file, and reported at a path naming the block.
- **Complexity.** This adds a second way to define a named configuration and
  another lookup path for `--cfg`.
  Keep the lookup rule short enough to state in one sentence, and make blocks
  behave identically to standalone files.

Design this as part of the revision of RFD D35 (Extends Overrides and Loader
Namespace), together with the other load-time-only fields.

[RFD 035]: ../rfd/035-multi-root-config-load-path-resolution.md
