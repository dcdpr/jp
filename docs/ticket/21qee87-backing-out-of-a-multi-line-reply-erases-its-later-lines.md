# Backing out of a multi-line reply erases its later lines

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-12
- **Label**: client=cli
- **Label**: package=jp_inquire
- **Label**: type=bug

Type a two-line reply into the inline reply widget (`Alt+Enter` between the
lines), move the cursor back to the first line, and press `Esc`.
The widget erases the second line from the screen before the interrupt menu is
drawn below.
The text is not lost: `ReplyOutcome::Back` carries the whole buffer, and the
query draft saved from it has both lines.
The screen suggests otherwise.

Raised in review of PR #1456.

## Cause

`InlineReply::prompt` writes `LEAVE_WIDGET` (`"\r\n\x1b[J"`) when reedline
returns with the cursor still inside the buffer, which `leaves_cursor_in_buffer`
reports for a host command (`Esc` backing out) and for an external break (the
prompt being closed).
The sequence moves down one row from the cursor and erases everything below, so
with the cursor on an earlier line it erases the buffer's later lines.

Reedline moves the cursor below the input itself for a submission and for
`Ctrl+C` (`Painter::move_cursor_to_end`), but skips it for a host command, which
it expects to resume from.

The closed-prompt path has the same problem and predates `Esc` backing out.

## Fix

Leave from the painter's end-of-input position rather than the cursor's.
That likely takes a change to the reedline fork, for instance moving the cursor
to the end before a host command or an external break exits.
Check first whether a move-to-end edit command bound ahead of the back-out host
command gets painted before reedline returns.

- [ ] Leave the widget below the whole buffer on `Esc` and on a close.
- [ ] Cover a multi-line reply with the cursor on its first line in
      `crates/jp_inquire/tests/inline_reply_pty.rs`, for both paths.
