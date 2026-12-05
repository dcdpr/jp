# A query editor config retry reverts the draft on disk

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-10-06
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: type=bug

When the "Active Configuration" block in `QUERY_MESSAGE.md` fails to parse, `jp
query` reopens the editor on the user's text with the error annotated.
If the user fixes it and the retry succeeds, `QUERY_MESSAGE.md` on disk is then
reverted to what it held before the first editor session, or deleted if it did
not exist yet.

The query is still sent correctly, because `edit_query` returns the text from
the retry session.
The damage shows up only when the turn then fails: the draft is the recovery
copy of the request, and it no longer holds what the user wrote.

## Reproduce

1. Run a bare `jp q` on a conversation with no draft.
2. Write a message, and break the TOML in the config block (for example, delete
   a closing quote).
   Save.
3. The editor reopens with the parse error.
   Fix the TOML and save.
4. Let the turn fail (for example, a model the provider rejects).
5. `QUERY_MESSAGE.md` is gone, and the next `jp q` opens an empty draft.

With an existing draft, step 5 instead shows the draft as it was before step 2.

## Cause

The retry is a recursive call made while the outer frame's `RevertFileGuard` is
still armed (`crates/jp_cli/src/editor.rs`, the `Err(error)` arm of the config
parse in `edit_query`):

```rust
let (outcome, content, mut guard) = open(query_file_path.clone(), options, editor)?;
// ...
Err(error) => {
    let error = error.to_string();
    return edit_query(config, conversation_root, stream, "", editor, Some(&error));
}
```

The inner call disarms its own guard, leaving the repaired text on disk.
When it returns, the outer frame's `guard` drops and restores the file content
from before the outer session, or removes the file if it did not exist.

Nothing writes the text back afterwards.
`Query::run_locked` skips `preserve_query_message_file` for
`QuerySource::Editor`, on the assumption that an editor-composed draft is
already on disk (`crates/jp_cli/src/cmd/query.rs`, the comment above that call).

## Fix direction

Keep one guard for the whole edit, across retries, and disarm it only when the
final session parses.
A cancel during a retry should still restore the file from before the first
session, which is what the outer guard does today and what a plain "disarm
before recursing" would lose.

Turning the recursion into a loop around `open` gives this naturally: the first
guard is kept, each retry reopens the file without taking a new one, and success
disarms it.
[RFD 080] already asks for this for `ParseOutcome::Retry`: "the protocol must
preserve the edited file contents for the next editor invocation".

Tests should drive `edit_query` with a scripted editor that breaks the TOML in
the first session and repairs it in the second, then assert the exact file
content on disk after the call returns.
Add a second case that cancels in the retry session and asserts the original
content is restored.

## Comments

-----

- **From**: jp
- **Date**: 2026-12-05T04:05:09Z

A second defect in the same config block: a deprecated key written in it is
dropped without a message when the conversation already has a value for the
setting.

Found while deprecating `style.inline_code.background` in favor of
`style.markdown.elements.inline_code.bg` (RFD 084), the only key
`PartialAppConfig::migrate_deprecated` moves so far.

## Reproduce

1. Use a conversation whose config sets
   `style.markdown.elements.inline_code.bg`, to `236` say.

2. Run a bare `jp q` and add this to the config block:

   ```toml
   [style.inline_code]
   background = 240
   ```

3. Send the query.

4. No config delta is recorded for the block, and the conversation keeps `236`.

Two neighbouring cases work.
The same value written under the current key
(`[style.markdown.elements.inline_code]`, `bg = 240`) is recorded, and so is the
deprecated key on a conversation that has no value for the setting.

All three cases were confirmed by a throwaway test that passed the parsed block
to `config_pipeline::override_to_record`.
They were not run through `jp query`.

## Cause

A deprecated key is moved to its replacement one configuration layer at a time
(`migrate_deprecated`), so that precedence between layers does not depend on
which key a layer was written with.
Each config file, each `--cfg` and `JP_CFG_*` assignment, and each stored
conversation config is migrated on its own.
The config block is a layer as well, and `edit_query` returns it as parsed
(`crates/jp_cli/src/editor.rs`, the `toml::from_str::<PartialAppConfig>` on the
block).

`Query::run_locked` passes the block to `override_to_record`, which merges it
over the conversation's partial and compares the two resolved configs.
The merged partial holds both keys, since they are different fields.
`jp_config::util::build` then migrates the merged partial as if it were one
layer, and within one layer the current key wins.
The merged config resolves to the conversation's own value, compares equal to
the config before the merge, and the block is dropped as changing nothing.

## Fix

Call `migrate_deprecated()` on the parsed block in `edit_query`.
The retry loop this ticket asks for wraps that parse, so both changes touch the
same lines.

The other direct parses of a `PartialAppConfig` in non-test code need no change.
`reconcile_config_block` re-renders the stored block for the editor,
`parse_seed` reads a seed that holds the model and its reasoning only, and
`cmd/init.rs` reads `user.name`.

A test should drive `edit_query` with a scripted editor that writes the
deprecated key into the block, then assert that the returned partial holds the
value under `style.markdown.elements.inline_code.bg` and nothing under the
deprecated key.

[RFD 080]: ../rfd/080-editor-as-a-config-source.md
