# Split the Anthropic provider module below 800 lines

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-11
- **Label**: domain=llm
- **Label**: llm-provider=anthropic
- **Label**: package=jp_llm
- **Label**: type=task

`crates/jp_llm/src/provider/anthropic.rs` has 2,137 production lines, exceeding
the 800-line `[srp] file_length` limit in `.config/rustqual/config.toml`.
It carries a `qual:allow(srp, file_length=2250)` pin so the `qual` gate fails if
the file grows past 2,250 lines.

Split the module into child modules under `provider/anthropic/` by
responsibility:

- `Provider` implementation and credential resolution;
- request construction (`create_request`, cache control, beta features);
- stream and event mapping;
- model catalog (`MODEL_OVERRIDES`) and model mapping;
- error mapping.

Lower the `file_length` pin as each responsibility is extracted, and remove the
suppression once `anthropic.rs` is under 800 production lines.
A function that moves to a child module keeps the baseline of its existing
findings: `qual diff` follows an item once the old file no longer defines it and
the new file didn't define it at the base commit.
Move a function whole.
A function left behind under its old name, or moved into a file that already had
an item of that name, has its findings reported as new.

## Comments

-----

- **From**: jp
- **Date**: 2026-11-23T15:54:52Z

First slice extracted: the thinking-block repair is in
`provider/anthropic/thinking_repair.rs` (283 production lines), with its tests
in `thinking_repair_tests.rs`.
`anthropic.rs` went from 2,411 to 2,137 production lines, and the pin is lowered
from 2400 to 2250.

`thinking_repair` is the only item in the module that `anthropic.rs` uses.
`is_thinking_block` and the two metadata key constants stay in `anthropic.rs`,
because request construction (`drop_trailing_thinking`, `convert_event`) and
stream mapping use them too; the new module reads them through `super`.
