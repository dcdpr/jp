# Report how a turn ended from `jp query`

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-15
- **Label**: client=cli
- **Label**: domain=conversation
- **Label**: package=jp_cli
- **Label**: relevant-rfd=D34
- **Label**: type=pre-rfd
- **Parent**: T-23cvdnh

`jp query` reports how a turn ended in three places, and none is complete.

- **The exit status**, after argument parsing, is 0, 1, or 130 (on SIGTERM or
  when Ctrl-C escalates to shutdown).
  Every runtime failure exits 1.
  A usage error exits 2 from `clap` before any turn starts.
- **The error printed on failure** names the cause.
  A stream error carries a `kind` in its metadata (`RateLimit`, `Timeout`,
  `Connect`, `Transient`, `InsufficientQuota`, `SubscriptionExhausted`, and
  others): a row in text output, and an entry `["kind", "<name>"]` in the
  `metadata` array of the error record on stderr under `-F json`.
  The value is the `Debug` name of `StreamErrorKind` (`cmd.rs`, `impl
  From<jp_llm::Error>`), which is not part of a documented stability contract.
- **A run that exits 0 says nothing.** A turn that finished, one the user
  stopped or aborted, one the model refused (T-0eyhhgp), and one truncated at
  the output-token limit (T-0ez6tx1) all exit 0.
  `Query::run` maps every `TurnEnding` to `()`.

A command plugin receives more detail than a shell caller: `query_complete`
reports `outcome` as `finished`, `stopped`, or `aborted` (T-1kyv4ex).

## Who needs the difference

A program that invokes `jp query` repeatedly handles each ending differently:
wait out a rate limit, retry a dropped stream, stop on a refusal, or surface an
unanswered prompt to a user.
W-0r53c6k has the sources that describe such programs.

T-0eyhhgp, T-0ez6tx1, and T-0eyhkvs each address one part of this problem.

## What to decide

- **The endings a caller can act on.** A first list: finished, stopped, aborted,
  refused, truncated, rate limited, stream failed, bounded (T-0n0pmyh), deferred
  on a prompt (T-23cvvws).
  Under RFD 049's `deny`, a refused prompt fails one tool call and the turn
  continues; it is not an ending unless the RFD decides it should be.
- **Which of them are failures.** T-0eyhhgp poses this for a refusal.
- **Where an ending is reported:** the exit status, the `error` record or a
  closing record under `-F json`, the conversation (T-0eyhkvs proposes the
  finish reason on the turn), or more than one.
- **Which exit statuses.** RFD D34 reserves 20 and 21, `clap` uses 2, and
  T-1fm7vp1 proposes 3 for a successful run that found no matches.
- **Whether `kind` becomes a stable contract**, with explicit names defined for
  callers.

Changing `jp query`'s exit status changes a contract scripts depend on, so this
requires an RFD.
