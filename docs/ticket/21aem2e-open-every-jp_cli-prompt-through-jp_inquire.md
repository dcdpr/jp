# Open every jp_cli prompt through jp_inquire

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-11
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: package=jp_inquire
- **Label**: relevant-rfd=092
- **Label**: type=task

`jp_cli` constructs `inquire` widgets itself at 19 places in 8 files, instead of
opening the prompt through `jp_inquire`:

| File                        | Widgets                         |
| --------------------------- | ------------------------------- |
| `bootstrap.rs`              | `Select`                        |
| `cmd/conversation/edit.rs`  | `Confirm`                       |
| `cmd/conversation/title.rs` | `Select`, `Text`                |
| `cmd/init.rs`               | `Text` x2, `Select` x3          |
| `cmd/lock.rs`               | `Select`                        |
| `cmd/plugin/dispatch.rs`    | `MultiSelect`, `Text`, `Select` |
| `cmd/target.rs`             | `Select` x2, `MultiSelect` x2   |
| `cmd/workspace/target.rs`   | `Select` x2                     |

## What going around `jp_inquire` costs

- **A close request is not honored before the prompt opens.** A prompt
  `jp_inquire` opens after `close_all` or a closed `PromptCloser` returns
  `OperationInterrupted` without drawing (`close::ensure_open`).
  These 19 draw themselves first, and erase themselves once their key reader
  sees the request.
- **Esc and Ctrl-C mean something different per site.** Each one maps
  `OperationCanceled` and `OperationInterrupted` itself.
  The conversation pickers report "No conversation selected." for both; a
  plugin's `compose` prompts and the editor re-open confirmation decline
  silently for both; the lock-wait select, the workspace pickers, the title
  picker and `jp init` return the raw `InquireError` for both.
  The title picker's manual-title field and every step of `jp init` end the
  command on Esc rather than going back a step.
- **Eight of them write past the printer** (T-0ffsv2r): seven hand `inquire` an
  `io::stderr()` of their own, and the editor re-open confirmation calls
  `.prompt()`, which uses `inquire`'s default writer.

## The guard

`.clippy.toml` lists `inquire`'s six prompt widgets under `disallowed-types`, so
a new direct use fails the lint.
Each of the 19 sites carries an `#[expect(clippy::disallowed_types)]` naming
this ticket, which stops compiling cleanly once the site no longer needs it.

## Work

- [ ] Give `jp_inquire` what the sites need and it does not have: a text prompt
      (initial value, placeholder, help message), a multi-select, a yes/no
      confirmation, and a list select with a starting filter and a help message.
- [ ] Decide once, in that API, what Esc and Ctrl-C mean for a prompt outside a
      turn, rather than per call site (RFD 092 phase 5 covers the split).
- [ ] Move each site over and remove its `#[expect]`.
- [ ] Take the writer from the printer at the sites T-0ffsv2r lists.
- [ ] Re-export `InquireError` from `jp_inquire` or give it an error type of its
      own, drop `inquire` from `jp_cli`'s dependencies, and ban it in
      `deny.toml` for every crate but `jp_inquire` (a `[bans] deny` entry with
      `jp_inquire` as its wrapper).

Done when `jp_cli` no longer depends on `inquire`.

Related: an `inquire` prompt that is open when a close is requested closes at
every call site, these included, because the fork's key reader consults the
check `jp_inquire` installs (T-1jbt5wm).
