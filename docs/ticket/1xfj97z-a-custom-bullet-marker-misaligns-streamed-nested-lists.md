# A custom bullet marker misaligns streamed nested lists

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-04
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: package=jp_md
- **Label**: relevant-rfd=084
- **Label**: type=bug

With `style.markdown.elements.bullet_marker.text` set to a marker that is not
one column wide, a nested list item in a streamed reply is indented by the
columns of the markdown source, not by the width of the marker its parent was
drawn with.

## Reproduce

```toml
[style.markdown.elements.bullet_marker]
text = "=>"
```

A reply of

```markdown
- parent one
  - child one
  - child two
- parent two
```

is printed as

```text
=> parent one
  => child one
  => child two
=> parent two
```

The children start at column 2 and the text of their parent at column 3.
Expected is a child's marker under the first character of its parent's text:

```text
=> parent one
   => child one
   => child two
=> parent two
```

## Cause

The chat renderer streams a list one item at a time.
`jp_md::buffer::Buffer` hands each item over as its own block with an `indent`,
which it computes from the source: the parent's indent plus the width of the
parent's marker as written (`content_column` in `buffer.rs`).
The formatter draws the item at that column.

Formatting a whole list in one call does not have the problem: `format_item` in
`jp_md::render` indents nested content by the width of the marker it wrote.

A marker one column wide, as `-` and `•` are, takes the same two columns as `-
` in the source, so the defaults line up.
An empty marker has the mismatch the other way: children at column 2 under a
parent at column 0.

Not checked: a code block inside a list item, which gets its indent from the
buffer the same way.
