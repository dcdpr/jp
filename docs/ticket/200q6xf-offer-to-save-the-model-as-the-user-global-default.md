# Offer to save the model as the user-global default

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-09
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: type=enhancement

`jp init` asks which model to use and writes it to the new workspace's
`.jp/config.toml`.
The user-global config keeps no model, so commands run outside that workspace,
or in a workspace whose config names none, have no model until one is
configured.

When no user-global config names `assistant.model.id`, `jp init` should also
offer to save the chosen model there.
A later `jp init` in another directory then finds that default, and can skip the
model question or offer the saved model first.

- [ ] Ask whether to save the chosen model as the user-global default when none
      is set.
- [ ] Write it with the same format-preserving merge `jp config set
      --user-global` uses, creating the file when missing.
- [ ] Skip the model question, or preselect the saved model, when the
      user-global config already names one.
