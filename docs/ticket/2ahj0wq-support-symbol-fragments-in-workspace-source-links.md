# Support symbol fragments in workspace source links

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-29
- **Label**: domain=tooling
- **Label**: package=jp-vite
- **Label**: package=jp-wiki
- **Label**: package=md-html
- **Label**: package=qual
- **Label**: relevant-rfd=127
- **Label**: relevant-rfd=128
- **Label**: type=feature

Documents can link to a workspace source file or to line numbers in it (RFD
128).
Line numbers go stale after edits above them, and a link to the whole file
leaves the reader to search the file manually (for example, the `AppConfig` link
in RFD D27 opens `lib.rs` at line 1).

Links should accept a symbol fragment instead, like rustdoc intra-doc links:

```markdown
[`AppConfig`]: ../../../crates/jp_config/src/lib.rs#AppConfig
[`Links::by_rfd`]: ../../crates/plugins/command/rfd/src/links.rs#Links::by_rfd
```

The site resolves the symbol to its current line span, opens the source explorer
with those lines highlighted, and fails the build if the symbol is missing.
On a Git forge and in an editor, the link still opens the file.

## Requirements

- **Definitions only.** `#AppConfig` matches the item defining `AppConfig`,
  never a reference, comment, or string literal.
- **In Rust.** JavaScript only supplies file contents via lookup and performs no
  source parsing.
- **Every document.** RFDs, tickets, wiki pages, and regular docs pages support
  symbol fragments, and `jp wiki check` validates them with the same rules.
- **More languages later.** Support Rust first, with JavaScript and other
  languages added behind the same link syntax and caller interface.

## What exists

- `crates/internal/qual/src/symbol.rs` indexes named items in a Rust file with
  `syn` by paths such as `Parser::run` and `<Parser as Display>::fmt`, each with
  its line span.
  It does not index enum variants or struct fields.
- `jp wiki check` rejects any source-link fragment that is not a line range
  (`lines_problem` in `crates/plugins/command/wiki/src/check.rs`), and checks
  code-span labels via substring search.
- `md-html-node` renders site documents in Rust (compiled to Wasm for the Node
  build), validates and rewrites source links in `workspace.rs`, and queries
  workspace paths via a `Lookup` callback.
  It is opt-in until T-2ahq9z4 is done; pages rendered by markdown-it apply the
  same rules in `source-links.mjs`.

## Decided

- Move the symbol index out of `qual` into a shared internal crate with one
  entry point taking a language, source text, and symbol path and returning
  matching line ranges.
  Both `jp wiki check` and the site use it.
- Parse Rust with `syn`, which the workspace already uses.
  Add `tree-sitter` behind the same entry point when supporting a second
  language; its stock `tags.scm` for Rust yields only bare item names without
  enclosing `impl` or module paths.
- Static builds run without the `jp` binary, so they resolve symbols through the
  `md-html-node` Wasm module.
  This waits on T-2ahq9z4 making `md-html` the sole site renderer so symbol
  lookup does not have to be duplicated in JavaScript.

## To settle while implementing

- **Module size.** Measure what `syn` adds to the Wasm module.
- **Reading source files.** Because the Wasm module has no filesystem access,
  `Lookup` must also return file contents for links with symbol fragments.
- **Ambiguous names.** Fail and require a longer path, or support rustdoc
  disambiguators such as `struct@Name`.
- **Trait methods.** `<Parser as Display>::fmt` requires escaping in Markdown
  link destinations, so a shorter spelling may be useful.
- **Highlighted span.** Highlight the entire item including doc comments, or
  only its signature.
- **Parser limitations.** Re-exports and macro-generated items are absent from
  surface syntax, so links must target the defining file.
