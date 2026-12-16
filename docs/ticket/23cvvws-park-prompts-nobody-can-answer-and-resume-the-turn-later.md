# Park prompts nobody can answer and resume the turn later

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-15
- **Label**: domain=conversation
- **Label**: package=jp_cli
- **Label**: relevant-rfd=018
- **Label**: relevant-rfd=023
- **Label**: relevant-rfd=049
- **Label**: type=pre-rfd
- **Parent**: T-23cvdnh

When a turn reaches a prompt in non-interactive mode (`--no-interactive` or no
terminal), `jp` decides for the user:

- a tool whose `run` mode is `ask` or `edit` runs as if approved
  (`decide_permission`);
- a tool's question for the user goes to the inquiry model, and a request for a
  secret fails the call;
- a tool result configured for review (`result = "ask"` or `"edit"`) is
  delivered without review.

RFD 049 (in discussion) turns this into a policy per prompt kind: `deny`, the
default, `auto`, or `defaults`.
It lists queueing as a non-goal.

Under either behavior, an unattended turn that reaches a decision it should not
make alone either decides anyway or fails.
W-0r53c6k records an account in which such decisions (which variant, a missing
credential) were the main bottleneck for an unattended system.

This ticket proposes a fourth outcome, `defer`: record the inquiry as pending,
end the turn in a resumable state, and exit with a status indicating a pending
prompt.
The user answers later and the turn resumes from that answer.

## What it builds on

- The prompt recorded as an inquiry event before anyone is asked (RFD 018).
- A turn that can resume after its process has exited (RFD 023), including that
  RFD's open question about tools that already ran.
- A turn ending a caller can distinguish from a failure (T-23cvvwr).

## Questions for the RFD

- Whether `defer` is a fourth `detached` mode in RFD 049 or an RFD that extends
  it.
- How pending inquiries are listed and answered across conversations.
- What happens to sibling tool calls in the same cycle as a deferred prompt.
- Whether a plugin that declines a forwarded prompt (T-1hva7by) can ask for it
  to be parked.
- How long a parked inquiry stays valid while the workspace changes under it.
