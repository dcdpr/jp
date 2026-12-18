# Reject control characters in label values

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-18
- **Label**: domain=conversation
- **Label**: package=jp_cli
- **Label**: package=jp_label
- **Label**: type=bug

A label value can contain a tab, a NUL byte, or another control character.
`jp conversation show` and `jp conversation label ls` print each label as a
shell word to paste into `--label`, and control characters do not survive
round-tripping: a terminal copies a tab as spaces, so the pasted selector
matches nothing, and `shlex::try_quote` cannot quote a NUL byte at all.
Control characters also reach the confirmation prompt's preamble, which the
prompt widget renders without the printer's sanitizer.
Raised in review of #1485.

Where values enter `Labels`:

- **Label commands.** `run_command` in `crates/jp_cli/src/cmd/label/resolve.rs`
  keeps every non-empty stdout line as written: no trimming, no check.
  Its doc comment says splitting on lines "lets a value contain any character".
  `git log -1 --format='%h%x09%s'` stores a tab, and `-z`-style output stores a
  NUL byte.
- **Literal rule values** in `conversation.labels` config are not checked
  either; `jp_config::conversation::label` only validates keys.
- **CLI tokens** pass through `jp_label::parse_token`, which trims the value but
  only validates the key.
- **`Labels` itself** replaces `\r` and `\n` with spaces (`single_line`) and
  accepts everything else.
- **Vocabulary values** are the only path that rejects these via
  `jp_label::validate_value`, which disallows control characters and leading or
  trailing whitespace.

`jp_label` is shared with the ticket, wiki, and rfd plugins, so a change to
`parse_token` or `Labels` reaches their labels too.

## Proposal

Reject any value that fails `validate_value` on write, accepting the breaking
change for inputs that are currently stored or normalized:

- `parse_token` validates the value as well as the key, covering `jp
  conversation label add/set/rm`, `--label` selectors, the vocabulary, and
  ticket and wiki tokens (the lossy readers already report rejected tokens).
- Label rules check their literal values the same way.
- Command output is trimmed per line, and any line still containing a control
  character fails the rule using the existing failure paths: automatic rules
  warn and drop the label, while user-invoked aliases return an error.
- Reading stored labels never fails to load a conversation: `single_line`
  replaces every control character with a space, so existing data loads cleanly.

The comment in `label_word` (`crates/jp_cli/src/format.rs`) claiming a label
value cannot contain a NUL becomes true once this lands.

## Open questions

- Beyond control characters, which characters count as problematic?
  The Unicode bidi controls (U+202A to U+202E, U+2066 to U+2069) make a label
  display differently from how it pastes.
  Other format characters are riskier to ban, since the zero-width joiner
  appears inside emoji.
- Should line breaks in a CLI token be rejected, or continue being replaced with
  spaces as `Labels` currently documents?
- Should command output with leading or trailing whitespace be trimmed or
  rejected?
  Trimming suits output like `wc -l`, which pads with spaces.
