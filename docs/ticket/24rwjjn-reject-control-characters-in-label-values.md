# Reject control characters in label values

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-18
- **Label**: domain=conversation
- **Label**: package=jp_cli
- **Label**: package=jp_label
- **Label**: type=bug

A label value can hold a tab, a NUL, or another control character.
`jp conversation show` and `jp conversation label ls` print each label as a
shell word to paste into `--label`, and such a value doesn't survive that: a
terminal copies a tab as spaces, so the pasted selector matches nothing, and
`shlex::try_quote` can't quote a NUL at all.
The characters also reach the confirmation prompt's preamble, which the prompt
widget draws without the printer's sanitizer.
Raised in review of #1485.

Where values enter `Labels` today:

- **Label commands.** `run_command` in `crates/jp_cli/src/cmd/label/resolve.rs`
  keeps every non-empty stdout line as written: no trimming, no check.
  Its doc comment says splitting on lines "lets a value contain any character".
  `git log -1 --format='%h%x09%s'` stores a tab, and `-z` style output a NUL.
- **Literal rule values** in `conversation.labels` config are not checked
  either; `jp_config::conversation::label` only validates keys.
- **CLI tokens** pass through `jp_label::parse_token`, which trims the value but
  only validates the key.
- **`Labels` itself** folds `\r` and `\n` into spaces (`single_line`) and
  accepts everything else.
- **Vocabulary values** are the one path that already refuses these, through
  `jp_label::validate_value`: control characters and leading or trailing
  whitespace.

`jp_label` is shared with the ticket, wiki, and rfd plugins, so a change to
`parse_token` or `Labels` reaches their labels too.

## Proposal

Treat any value `validate_value` refuses as an error where it is written, and
accept the breaking change for inputs that used to be stored or folded:

- `parse_token` validates the value as well as the key, covering `jp c label
  add/set/rm`, `--label` selectors, the vocabulary, and ticket and wiki tokens
  (the lossy readers already report rejected tokens).
- Label rules check their literal values the same way.
- Command output is trimmed per line, and a line that still holds a control
  character fails the rule, using the existing failure paths: an automatic rule
  warns and drops the label, an alias the user named is an error.
- Reading stored labels never fails a conversation: `single_line` widens to fold
  every control character to a space, so existing data loads and becomes valid.

The comment in `label_word` (`crates/jp_cli/src/format.rs`) claiming a label
value cannot contain a NUL becomes true once this lands.

## Open questions

- Beyond control characters, which characters count as problematic?
  The Unicode bidi controls (U+202A to U+202E, U+2066 to U+2069) make a label
  display differently from how it pastes.
  Other format characters are riskier to ban, since the zero-width joiner
  appears inside emoji.
- Should line breaks in a CLI token be rejected, or keep folding to a space as
  `Labels` documents today?
- Should command output with leading or trailing whitespace be trimmed or
  rejected?
  Trimming suits output like `wc -l`, which pads with spaces.
