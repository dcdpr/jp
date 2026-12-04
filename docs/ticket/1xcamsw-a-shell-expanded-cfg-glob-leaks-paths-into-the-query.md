# A shell-expanded `--cfg` glob leaks paths into the query

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-04
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: type=enhancement

An unquoted glob after `-c` is expanded by the shell before `jp` runs:

```sh
jp q -c .jp/tools/ssh/*.toml fixed, I added Home to the list
# argv: q -c .jp/tools/ssh/copy.toml .jp/tools/ssh/run.toml fixed, ...
```

`--cfg` takes one value per occurrence, so it loads `copy.toml` only.
`run.toml` is a plain word, so clap appends it to the positional query, and
`Query::resolve_query` sends `.jp/tools/ssh/run.toml fixed, I added Home to the
list` to the model.
Nothing says the second file was not loaded.

`--cfg` expands a quoted glob itself (`-c '.jp/tools/ssh/*.toml'`), which covers
the intent.
This ticket is about the unquoted form.

## Options considered

- **Claim the words, with a confirmation.** Keep `-c` single-valued, and let it
  claim free-text words written directly after its value when each is an
  existing config file, asking first the way `-t` does for an unknown tool
  (`OptionalValue::claim` / `Claim::Confirm` in `cli/flag.rs`).
  Refusing, or running non-interactively, fails with an error pointing at
  repeating `-c`, quoting the glob, or `--`.
  This needs a `FreeText::take` to go with `give`, a prompt before config
  loading (today nothing prompts while arguments are read), and a check that
  clap's indices for the global `-c` compare with the subcommand's positional
  indices.
- **Error only.** The refusal branch above, without the accept path.
- **`num_args(1..)` on `-c`.** Rejected: `-c` is global, and it would swallow
  every following non-flag word, on commands with free text and without.

Both remaining options were judged too much (magic, or friction from errors)
when `--cfg` globbing landed.
Revisit if the unquoted form keeps biting.
