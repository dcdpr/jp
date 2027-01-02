# Preserve short-form values when a later layer adds fields

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-15
- **Label**: package=jp_config
- **Label**: relevant-rfd=162
- **Label**: type=enhancement

Many settings take a short form (a string or list) or a table with fields.
When a later config file writes fields over a short form, most types discard the
short-form value:

```toml
# workspace
[conversation.labels]
stage = "review"

# later file
[conversation.labels.stage]
run = "allow"
```

resolves to `{ run = "allow" }`, and the label loses `review`.

The dotted key for the same change, `--cfg conversation.labels.stage.run=allow`,
fails as an unknown key.
RFD 162 makes it resolve as the file does (T-2cmtdsj), so it then loses `review`
too.

Where the short form maps onto one field of the table, it should become that
field before the later layer applies, so the example resolves to `{ value =
"review", run = "allow" }`.

## Types

The short-or-table types found so far:

| Setting                            | Short form becomes              | Current file behavior | Current dotted `--cfg` behavior |
| ---------------------------------- | ------------------------------- | --------------------- | ------------------------------- |
| Label rule                         | `{ value }`                     | replaces              | fails                           |
| Prompt section                     | `{ content }`                   | replaces              | fails                           |
| Plain prompt string                | `{ value, strategy = replace }` | keeps                 | keeps                           |
| Command                            | `{ program, args }`             | replaces              | keeps                           |
| URL attachment                     | `{ type, path, params }`        | n/a                   | keeps                           |
| `extends` entry                    | `{ path }`                      | not checked           | n/a                             |
| Policy (`reasoning`, `tool_calls`) | `{ policy }`                    | not checked           | n/a                             |
| `enable`, `fan_out`                | `{ state }`, `{ enabled }`      | not checked           | not checked                     |

These have no field to map onto and keep replacing: a label value (literal
values and a command are alternatives), an example (`{ good, bad, reason }`), a
model id written as an alias, reasoning `off`/`auto`, and the API key variable
forms.

The plain prompt string already does this for files, in its merge
(`string_with_strategy`); that is the pattern to follow.

## Approach

- Give each type in the first table one conversion from its short form to its
  table.
- Use it during merging, and where an assignment switches a short form to its
  table (T-2cmtdsj), so a file and `--cfg` produce the same result, as RFD 162
  requires.
- Remove the ad-hoc conversions in the command shorthand, plain string, and URL
  attachment `assign` arms once the shared one covers them.

The command row is a behavior change for files: `[editor.cmd] args = [...]` over
`cmd = "code --wait"` keeps `code` instead of dropping it.

## Checklist

- [ ] Check the rows marked "not checked"
- [ ] One conversion per type, used by merge and assignment
- [ ] Tests comparing a file layer and a dotted `--cfg` key for each type
