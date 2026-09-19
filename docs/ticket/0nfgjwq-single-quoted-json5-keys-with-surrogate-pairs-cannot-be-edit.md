# Single-quoted JSON5 keys with surrogate pairs cannot be edited by name

- **Status**: Todo
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-09-19
- **Implements**:
- **Label**: package=json_edit
- **Label**: type=bug

## Reproduction

At `a75a2d6f`, this regression test fails:

```rust
use json_edit::Document;

let doc = Document::parse_json5(r"{'\uD83D\uDE80': 1}").unwrap();
doc.as_object().unwrap().set("🚀", "2");
assert_eq!(doc.to_string(), r"{'\uD83D\uDE80': 2}");
```

Actual output:

```json5
{'\uD83D\uDE80': 1,"🚀": 2}
```

The test was run as an isolated probe and failed with that exact output.
It was removed after recording this ticket, leaving the committed suite passing.

## Cause

`Member::key` decodes string tokens with `serde_json`, falling back to
`serde_json5`.
This resolves ordinary escaped keys and double-quoted UTF-16 surrogate pairs,
but single quotes force the JSON5 decoder.
That decoder does not combine surrogate pairs, so decoding fails and the key is
invisible to lookup.
`set` appends a duplicate; `get`, `get_object`, and `remove` cannot locate the
original by its decoded name.

Commit `ed84ade6` fixes escaped-key lookup generally but deliberately does not
add a custom JSON5 string decoder for this remaining case.
`json_edit` is not currently used by JP's config writer; this must be resolved
before the lossless editing integration proposed by RFD D02.

## Required behavior

- Decode paired UTF-16 escapes in single-quoted JSON5 keys into the
  corresponding Unicode scalar.
- Read, update, recursively merge, and remove the key by its decoded name
  without duplicating it.
- Preserve the original key spelling when editing its value.
- Keep support for JSON5-specific escapes such as `\x61` and escaped single
  quotes, with explicit handling of malformed surrogate sequences.

Resolve this in the JSON5 decoder or a tested decoding boundary.
Ad hoc replacement of quote characters is unsafe for keys containing quotes,
backslashes, or line continuations.
