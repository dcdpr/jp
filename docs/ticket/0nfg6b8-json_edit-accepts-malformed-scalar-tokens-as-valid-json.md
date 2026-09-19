# json_edit accepts malformed scalar tokens as valid JSON

- **Status**: Todo
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-09-19
- **Implements**:
- **Label**: package=json_edit
- **Label**: type=bug

## Reproduction

At `a75a2d6f`, every assertion below fails because `Document::parse` returns
`Ok`:

```rust
use json_edit::Document;

for input in ["", "01", "1.", "1e", "-", "\"unterminated", r#""\q""#, "\u{000b}1"] {
    assert!(Document::parse(input).is_err(), "accepted {input:?}");
}
```

An isolated probe collected the accepted inputs and compared them against an
empty list.
The failure contained every input above.
The probe was removed after recording the evidence; the committed suite remains
passing.

## Cause and impact

`parser::Parser::parse_value` consumes string and number tokens without
validating their contents.
`lex_string` returns `SyntaxKind::String` for unterminated strings; `lex_number`
accepts missing exponent digits, missing fraction digits, and a bare sign.
The lexer also treats vertical tab and form feed as whitespace in strict JSON.
`Parser::parse` skips parsing a value entirely when the input is empty.

This contradicts `Document::parse`'s promise to report syntax errors.
Callers can treat malformed source as validated, edit it, and emit a document
that a JSON decoder rejects.
`json_edit` is not wired into JP's current config writer; RFD D02 proposes that
integration.

The separate trailing-comma defect was fixed in `a75a2d6f` and should not be
reopened here.

## Required behavior

- Strict JSON rejects malformed numbers, invalid or unterminated strings,
  invalid whitespace, and a missing root value.
- Diagnostics carry the offending byte offset while the lower-level parser
  retains the source for lossless error recovery.
- Valid JSON5 extensions remain accepted only in the JSON5 dialect.

Keep validation consistent between the lexer and parser.
This needs a grammar-validation pass with a dialect test matrix, not an
additional check in `Member::key` or a whole-document value deserialization that
silently limits valid number sizes.
