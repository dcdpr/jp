# Link documents to a symbol in a source file, as rustdoc does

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

A document can link to a source file or to lines of it (RFD 128).
Line numbers go stale with every edit above them, and a link to the whole file
leaves the reader to search it: in RFD D27, `AppConfig` opens `lib.rs` at the
top.

A link should be able to name an item instead, the way rustdoc's do:

```markdown
[`AppConfig`]: ../../../crates/jp_config/src/lib.rs#AppConfig
[`Links::by_rfd`]: ../../crates/plugins/command/rfd/src/links.rs#Links::by_rfd
```

The site resolves the item to its current lines, opens the explorer there with
them highlighted, and fails the build when the file has no such item.
On a forge and in an editor the link still opens the file.

## Requirements

- **Definitions only.** `#AppConfig` finds the item named `AppConfig`, never a
  use of it, a comment, or a string.
- **In Rust.** The JavaScript side looks up an answer and holds no parsing.
- **Every document.** RFDs, tickets, wiki pages, and the rest of the site, with
  `jp wiki check` accepting the same links by the same rules.
- **More languages later.** Rust first, with JavaScript and others added without
  changing the link syntax or the callers.

## What exists

- `crates/internal/qual/src/symbol.rs` indexes the named items of a Rust file
  with `syn`, by paths such as `Parser::run` and `<Parser as Display>::fmt`,
  each with its line span.
  It has no enum variants or struct fields.
- `jp wiki check` rejects any fragment on a source link that is no line range
  (`lines_problem` in `crates/plugins/command/wiki/src/check.rs`).
  Its guard on code-span labels is a substring search.
- `md-html-node` renders the site's documents in Rust, compiled to WebAssembly
  and called from the site's Node build.
  It checks and resolves links to source files (`workspace.rs`), and asks the
  build what is at a path through a callback, `Lookup`.
  It is opt-in until T-2ahq9z4 is done; pages rendered by markdown-it get the
  same rules from `source-links.mjs`.

## Decided

- The index moves out of `qual` into an internal crate with one entry point: a
  language, a source text, and an item path in, the matching line ranges out.
  `jp wiki check` and the site both use it.
- Rust is parsed with `syn`, which the workspace already uses. tree-sitter can
  come in behind the same entry point with the second language.
  Its stock `tags.scm` for Rust gives an item's bare name, without the `impl` or
  module around it.
- The static build runs without `jp`, so it gets its answers from the
  WebAssembly module that renders the documents.
  This waits for `md-html` to become the site's only renderer (T-2ahq9z4), so
  the lookup is not needed in JavaScript too.

## To settle while implementing

- **Module size.** What `syn` adds to the module is not measured.
- **Reading the files.** The module has no file access, so `Lookup` has to
  return the text of each file a link names an item in as well.
- **Ambiguous names.** Fail and ask for a longer path, or add rustdoc's
  disambiguators, such as `struct@Name`.
- **Trait methods.** `<Parser as Display>::fmt` needs escaping in a markdown
  destination, so a shorter spelling may be wanted.
- **Which lines are highlighted.** The whole item with its doc comment, or its
  signature.
- **Out of reach for a parser.** Re-exports and items a macro generates aren't
  in the file's syntax, so a link has to name the file that defines the item.
