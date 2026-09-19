# Comfort changes reference titles containing escaped entity ampersands

- **Status**: Todo
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-09-19
- **Label**: domain=tooling
- **Label**: package=comfort
- **Label**: type=bug

`comfort --reference-links` changes the rendered title of an existing reference
definition when a backslash precedes an entity ampersand.

Reproduction:

```markdown
Read [named] and [numeric].

[named]: /docs "\&copy;"
[numeric]: /docs '\&#65;'
```

Using the locked comrak 0.52 parser, the input's HTML is:

```html
<p>Read <a href="/docs" title="\©">named</a> and <a href="/docs" title="\A">numeric</a>.</p>
```

After `format_markdown_with` with `reference_links: true`, the titles become `©`
and `A`: the backslashes disappear.
A temporary pipeline regression established the input HTML first, then failed on
the complete formatted HTML.
The reproduction test was removed before filing so the checked-in suite remains
green.

`parse_quoted_title` in `crates/contrib/comfort/src/format.rs` decodes backslash
escapes but retains character references.
Comrak's `strings::clean_title` decodes entities before backslash escapes.
Those operations do not commute: a backslash before `&copy;` is followed by a
non-ASCII character after entity decoding, so comrak retains it.
A backslash before an ordinary ampersand, such as `A \& B`, is removed.

Do not simply encode every escaped ampersand as `&amp;`: that changes the first
title into literal `&copy;`, which is also different from the input under the
parser Comfort uses.
Keeping every backslash would instead break ordinary escaped ampersands.
Reconcile title decoding and source serialization with the parser rather than
adding an entity-name special case.

Acceptance: exact Markdown and rendered-HTML regressions through
`format_markdown_with`, including named and numeric entities, ordinary escaped
ampersands, escaped backslashes, and idempotence.
Preserve inline-title conversion and existing-definition reuse.
Establish any upstream CommonMark discrepancy separately from the formatter's
round-trip contract.
