# RFD 152: Frontend-Neutral Turn Loop

- **Status**: Discussion
- **Category**: Design
- **Authors**: jp
- **Date**: 2026-12-24
- **Required by**: [RFD 157]
- **Summary**: Replaces direct printer, prompt backend, and signal-handler calls
  in the turn loop with typed frontend message streams.

## Summary

The turn loop communicates with its frontend through two streams of typed,
serializable messages.
Messages to the frontend report conversation stream changes, activities,
notices, and prompts, while messages to the turn carry prompt answers and
interrupts.
Rendering output, presenting prompts, and handling signals belong to the
frontend, with the terminal as one implementation.

## Motivation

A turn started from `jp serve web` runs every tool configured with `run = "ask"`
without asking, and the browser shows nothing until the turn loop has persisted
a whole response.
The plugin host starts that turn with `Printer::sink()` as its output and
`interactive = false`, because the turn loop can only render output and show
prompts on the local process terminal.

The turn loop is coupled to the local terminal in four places:

- **Output.** `drive_turn` takes an `Arc<Printer>` and builds a `TurnView` and a
  `ToolRenderer` around it.
  Both hold terminal state, such as the markdown buffer, the reasoning-region
  shading, and the pending blank line between a tool result and subsequent text.
- **Status.** The waiting indicator, model lookup, MCP startup, stream retry,
  reasoning window, tool preparation, and tool progress are status regions ([RFD
  091]) that `Printer` renders and refreshes on a timer.
- **Prompts.** Pre-turn plugin binary approval, tool approval, tool questions,
  result review, and model fallback go through `PromptBackend`, whose methods
  write to a terminal writer and return keypresses or menu choices.
  The approval prompt is the menu `y/Y/n/N/p/r/e`.
- **Interrupts.** The turn loop registers handlers on `SignalRouter` and
  displays the interrupt menu.
  A turn without a terminal forces interrupt actions to `stop`, and receives
  explicit actions through `TurnInterrupts`.

Three areas depend on removing this coupling:

- A plugin frontend cannot stream a response or prompt for tool approval.
  `jp-serve-web` polls the stored conversation, and the chat bridge runs write
  tools without confirmation (T-1hetcnt).
- The turn loop cannot run in a different process from its frontend, which [RFD
  027] requires.
  [RFD 113] names "output and interaction inversion" as an RFD of its own, and
  [RFD 026] extracts the loop with `Printer` still in its signature.
- Turn-loop tests answer prompts with menu keypresses, which couples them to how
  terminal prompts are rendered.

## Design

### What a user sees

In a terminal, `jp query` produces the same output, prompts, and interrupt
menus, rendered by the terminal frontend in `jp_cli` from turn-loop messages.

Until plugin prompt forwarding lands (T-1hva7by), a turn started over the plugin
protocol continues to start in non-interactive mode (`interactive = false`,
sending no prompts) with a frontend that discards output and forwards plugin
`interrupt` requests.
Relaying the messages and prompts to plugins uses the message types defined
here.

### Two message streams

```text
               TurnToFrontend, in order
┌───────────┐ ─────────────────────────▶ ┌──────────┐
│ turn loop │                            │ frontend │
└───────────┘ ◀───────────────────────── └──────────┘
               FrontendToTurn
```

| Family        | Direction   | Description                                                |
| ------------- | ----------- | ---------------------------------------------------------- |
| Stream change | to frontend | A conversation event was appended, inserted, amended, or   |
|               |             | retracted, or a streaming delta arrived or was discarded.  |
| Activity      | to frontend | Long-running work the turn is waiting on, from start to    |
|               |             | completion.                                                |
| Notice        | to frontend | A standalone user-facing line not tied to any conversation |
|               |             | event.                                                     |
| Prompt        | to frontend | A prompt waiting on user input, or notification that an    |
|               |             | open prompt has closed.                                    |
| Outcome       | to frontend | How the turn ended.                                        |
| Answer        | to turn     | The user's answer to an open prompt, or a frontend         |
|               |             | `Decline` when the prompt kind cannot be presented.        |
| Interrupt     | to turn     | An interrupt request, with or without an explicit action.  |

```rust
/// Messages sent by a running turn to its frontend in chronological order.
pub enum TurnToFrontend {
    /// Incremental content for a response part that the provider is still
    /// streaming. `index` is scoped to the active provider streaming cycle;
    /// deltas at `index` stay provisional until finalized by `Appended` or
    /// cleared by `Discarded`.
    Delta { index: usize, part: PartDelta },

    /// A complete event appended to the tail of the conversation stream.
    /// `index` names the `Delta` slot in the active streaming cycle that this
    /// event finalizes, or `None` for non-streamed events (`ChatRequest`,
    /// `ToolCallResponse`, and inquiries).
    Appended {
        id: EventId,
        index: Option<usize>,
        event: ConversationEvent,
    },

    /// A non-tail event inserted into the conversation stream immediately
    /// after `after` (or at index 0 when `None`), such as a synthetic
    /// interrupted `ToolCallResponse` inserted after an orphaned request by
    /// `ConversationStream::sanitize`.
    Inserted {
        id: EventId,
        after: Option<EventId>,
        event: ConversationEvent,
    },

    /// An updated version of an already-appended event, such as a tool call
    /// after its argument formatter produces a description.
    Amended { id: EventId, event: ConversationEvent },

    /// Removes events from the conversation stream relative to the stored
    /// snapshot at session start (including `--replay` or `--no-edit` trims,
    /// `sanitize` removals, provider refusals, mid-stream retries after a
    /// flushed block, model-choice turn restarts, and `abort` interrupts).
    Retracted { ids: Vec<EventId> },

    /// Drops provisional `Delta` state without appending an event: `Some(index)`
    /// when a flushed buffer produces no event (such as a whitespace-only
    /// message) or an incomplete tool call is dropped at cycle end, or `None`
    /// when all open `Delta` buffers reset on retry, continuation, refusal, or
    /// abort.
    Discarded { index: Option<usize> },

    /// An activity started, updated its status detail, emitted output, or
    /// ended.
    Activity(ActivityUpdate),

    /// A standalone user-facing notice not tied to a conversation event, such
    /// as a provider warning or a truncated tool-result notice.
    Notice(Notice),

    /// A prompt that requires user input before the blocked part of the turn
    /// can continue.
    Prompt { id: PromptId, prompt: Prompt },

    /// Cancels an open prompt because the turn does not need its answer.
    PromptClosed { id: PromptId },

    /// Acknowledges that the turn accepted an `Interrupt` or `Act` message for
    /// execution.
    InterruptTaken { id: InterruptId },

    /// Final message indicating how the turn ended (completed, stopped,
    /// aborted, or failed). No further messages follow.
    Ended(TurnOutcome),
}

/// Messages sent by a frontend to a running turn.
pub enum FrontendToTurn {
    /// The user's typed answer to an open prompt.
    Answer { id: PromptId, answer: Answer },

    /// Declines an open prompt because the frontend cannot present that prompt
    /// kind; distinct from a user answering "no" (`Skip`).
    Decline { id: PromptId },

    /// An interrupt request without an explicit action. The turn applies its
    /// configured phase action or sends an interrupt prompt.
    Interrupt { id: InterruptId },

    /// An interrupt with an explicit action (`stop`, `abort`, or `reply`).
    Act { id: InterruptId, action: InterruptAction },
}
```

### Stream changes

A `Delta` carries the same four kinds of content as `EventPart` ([RFD 012]):
message, reasoning, structured, and tool call.
`Delta.index` is scoped to the active provider streaming cycle, which providers
may interleave and flush out of index order.
When the event builder finalizes the parts at `index` into a
`ConversationEvent`, the turn sends `Appended` with `index: Some(index)` so the
frontend replaces that provisional slot without matching payloads.
When flushing `index` produces no event (such as a whitespace-only message) or
drops an incomplete tool call at cycle end, the turn sends `Discarded { index:
Some(index) }`; resetting the whole cycle sends `Discarded { index: None }`.

Stream-change messages apply relative to the stored conversation snapshot held
under the conversation lock when the turn session opens.
Every event the turn appends to the tail of the conversation stream reaches the
frontend as `Appended` (`index: None` for `ChatRequest`, `ToolCallResponse`, and
inquiries), while any interior event spliced into the stream (such as a
synthetic `ToolCallResponse` inserted immediately after an orphaned
`ToolCallRequest` by `ConversationStream::sanitize`) reaches the frontend as
`Inserted { id, after, event }`.
Whenever the turn removes events from the conversation stream, whether they
belonged to that initial stored snapshot (trimmed at the turn-start commit point
by `--replay` or `--no-edit`, or dropped by `sanitize`) or were announced
earlier in the turn via `Appended` or `Inserted` (on `FinishReason::Refused`, on
a mid-stream retry after a flushed block, on a model-choice turn restart, or on
an `abort` interrupt), it emits `Retracted { ids }` naming the removed Event IDs
([RFD 097]) before any replacement events.
An append-only terminal frontend leaves lines already written to scrollback in
place (and ignores historical `Inserted` repairs), whereas a transcript frontend
applies `Appended`, `Inserted`, `Amended`, and `Retracted` against the starting
snapshot so its live state matches a full conversation replay without reloading
from disk.

Messages carry raw provider and tool content without styling or layout.
The frontend applies `style.*` configuration and performs display sanitization
([RFD 096]).

### Activities

Each activity has an ID, a kind, and explicit start and end updates.

| Kind                 | Detail                                          |
| -------------------- | ----------------------------------------------- |
| Requesting           | Current stage of the provider request.          |
| Resolving the model  | Target model ID.                                |
| Starting MCP servers | MCP servers still starting.                     |
| Retrying             | Attempt number and retry delay.                 |
| Preparing tool calls | Tool calls whose arguments are still streaming. |
| Running tool calls   | Tool calls in progress.                         |

The frontend owns animation timers and elapsed-time display.
The turn sends activity start, detail updates, and completion updates, never
timer ticks.
Lines written to stderr by a running tool are sent as output updates on that
activity.

The reasoning window ([RFD 091]) is not an activity; it is how the terminal
frontend renders reasoning deltas.

### Prompts

| Prompt          | Sent when                                    | Answers                                 |
| --------------- | -------------------------------------------- | --------------------------------------- |
| Plugin approval | During turn preparation (before the opening  | Run for this turn, run and remember in  |
|                 | request is stored), a plugin binary requires | the plugin approval store, or refuse.   |
|                 | confirmation under [RFD 077].            |                                         |
| Tool approval   | A tool call has run mode `ask` or `edit`,    | Run (with final arguments) or skip      |
|                 | and no turn-scoped decision is active.       | (with an optional reason). Either       |
|                 |                                              | decision can apply for the turn.        |
| Tool question   | A tool raises an inquiry routed to the user. | An answer value, or cancelled.          |
| Result review   | A tool call has result mode `ask` or `edit`. | Deliver, skip, or replace with edited   |
|                 |                                              | text.                                   |
| Interrupt       | An `Interrupt` arrives and the configured    | While streaming: continue, reply with   |
|                 | action is `prompt`.                          | text, stop, abort.                      |
|                 |                                              | While tools run: continue, respond with |
|                 |                                              | optional text, stop, restart.           |
| Model choice    | The provider does not serve the configured   | One of the available models from the    |
|                 | model.                                       | provider, or none.                      |

A plugin approval prompt carries the plugin name and kind, the binary path and
SHA-256 digest, the environment where it runs, and why confirmation is needed.
Refusing an optional tool-serving plugin omits its tools from the turn with a
`Notice`; refusing a plugin required by a forced tool (`--tool-use` /
`assistant.tool_choice`) or execution runner fails turn preparation before
storing the opening `ChatRequest`.

- **Answers are typed.** A prompt carries the question and the data needed to
  decide.
  Keys, menus, `InlineReply`, and `EditorBackend` ([RFD 088]) belong to the
  frontend.
  Printing tool arguments as JSON and editing them are terminal UI actions that
  resolve to a typed run answer.
- **Any prompt can be declined.** A frontend sends `FrontendToTurn::Decline`
  when it cannot present a given prompt kind (such as a secret prompt on a chat
  surface).
  `Decline` is distinct from a user answering "no" (`Skip`), from a frontend
  disconnecting (which sends no message), and from starting a non-interactive
  turn (`interactive = false`, which sends no prompts, refuses unapproved plugin
  binaries under [RFD 077], and auto-approves `ask` and `edit` tools until [RFD
  049] lands).
  Before [RFD 049] lands, a declined plugin, tool-approval, result-review, or
  model-choice prompt refuses the action (fail-closed, never falling back to
  `!interactive` auto-approval), a declined interrupt prompt stops the turn, and
  a declined tool question uses its configured default or fails the call when
  none exists.
  Once [RFD 049] lands, its configured `detached` policies (`detached.run`,
  `detached.deliver`, `detached.tool`) govern `Decline` only for tool-approval,
  result-review, and tool-question prompts without blocking Phase 2 on [RFD
  049]; a declined plugin-approval prompt always refuses binary admission under
  [RFD 077] regardless of any tool's `detached` policy, a declined model-choice
  prompt always fails without substituting a model, and a declined interrupt
  prompt always stops the turn.
- **Prompts close.** `PromptClosed` closes an open prompt because the turn does
  not need its answer, matching the Closed Prompt concept in the glossary.
- **Multiple prompts can be open concurrently.** The frontend may answer them in
  any order, and the turn correlates each answer by `PromptId`.
- **Secret questions are marked.** Tool questions with a secret answer type are
  marked so neither the turn loop nor the frontend logs the answer.

Event recording stays in the turn loop.
The turn loop appends `InquiryRequest` before sending a tool-question prompt,
appends `InquiryResponse` after receiving the answer ([RFD 082]), and tracks
turn-scoped approval decisions.
The turn loop also retains the MCP Host role ([RFD 109]).
It handles requests from the JP MCP Server and sends a prompt whenever user
input is required.

### Interrupts

The frontend owns signal handling.
The terminal frontend registers on `SignalRouter` ([RFD 045]), sends `Interrupt`
on Ctrl-C, and maintains the escalation ladder from [RFD 092].

On `Interrupt`, the turn applies the interrupt action configured for the current
phase, or sends an interrupt prompt.
While an interrupt prompt is open during streaming, the turn does not read the
provider stream, so choosing `continue` resumes the stream if it is still open,
or continues from the partial response if the provider closed it.

`Act` carries an explicit action that requires no prompt.
The turn sends `InterruptTaken` when it acts on an `Interrupt` or an `Act`, and
`Ended` implicitly rejects any `Interrupt` or `Act` messages that the turn did
not consume.
The effect of `reply` depends on the phase the turn is in:

- **During streaming (or between phases):** Commits any partial assistant output
  and appends a new `ChatRequest`, which reaches the frontend as `Appended`.
- **During tool execution:** Cancels in-flight tool calls, records the reply
  text on each cancelled call's `ToolCallResponse` (reaching the frontend as
  `Appended`), and continues the turn into the next streaming cycle, matching
  `[r] Stop & respond` in the tool interrupt menu.

### Ordering and delivery

1. The frontend receives `TurnToFrontend` messages in the order the turn sent
   them.
2. The turn never drops messages, except activity stderr lines when the frontend
   falls behind.
3. The turn sends each prompt after all messages describing prior output, so a
   frontend processing messages in order displays the prompt below the output it
   refers to.
4. The turn does not wait for the frontend to render.
   Only an open prompt blocks the part of the turn waiting on its answer.
5. Every message is serializable.
   Messages contain no writers, closures, or channels, and reference events,
   tool calls, and prompts by ID.
6. A turn's message session opens in the outer turn driver before turn
   preparation (attachment resolution, plugin binary admission, model lookup,
   and MCP server startup) and spans preparation through the streaming and tool
   loop.
   The outer turn driver guarantees `Ended` is sent once on every exit path,
   including preparation errors before the loop starts (`Ended(Failed)`, such as
   a refused `--tool-use` plugin, failed MCP startup, or unknown model) and
   pre-commit interrupts (`Ended(Stopped)`), before closing `TurnToFrontend`.
7. If the `FrontendToTurn` stream closes before `Ended` (the frontend task
   exited and dropped its sender), the turn treats closure as an immediate
   `stop` interrupt: it closes open prompts, cancels running tools, persists
   state under the current phase's `stop` rule, and ends the turn rather than
   waiting on an unanswerable prompt.
   A reconnectable host or broker keeps `FrontendToTurn` open across client
   disconnects.

### Ownership

| Terminal frontend                                    | Turn loop                               |
| ---------------------------------------------------- | --------------------------------------- |
| `Printer`, `TurnView`, `ToolRenderer`, status        | `TurnCoordinator` and the event builder |
| regions                                              |                                         |
| `PromptBackend`, `ToolPrompter`, `InterruptHandler`, | `ToolCoordinator`, the MCP Host role,   |
| `InlineReply`, `EditorBackend`                       | turn-scoped approval decisions          |
| Signal handlers and escalation                       | Per-phase interrupt behavior            |
| Saving an unsent reply as the query draft            | Inquiry recording and conversation      |
|                                                      | writes                                  |

### Crate boundary

The message types are plain data.
They depend on `jp_conversation` and `jp_tool`, and on no crate that renders to
or reads from a terminal (`jp_printer`, `jp_inquire`, `jp_md`, `jp_term`).
They live in a dedicated `jp_turn` crate because the turn loop, the terminal
frontend, and a plugin relay in `jp_plugin` all depend on them.

## Drawbacks

- **A wide contract.** Every state the terminal shows needs a message, and a
  plugin relay exposes each variant on the plugin protocol surface.
- **A large change to dense code.** The turn loop, both coordinators, and their
  tests change.
  `turn_loop/tests.rs` alone is over 11,000 lines.
- **Channels replace direct calls.** Tracing why a line appeared requires
  reading both the turn loop and the frontend, and ensuring output renders
  before a prompt relies on the stream ordering guarantee instead of a direct
  flush.
- **Streamed text crosses the channel twice.** A streamed response part reaches
  the frontend first as `Delta` messages and again inside the final `Appended`
  event.

## Alternatives

### A trait per concern

[RFD 026] proposes a `ResponseRenderer` trait alongside `PromptBackend`.
Callbacks work in-process, but running the turn loop in another process requires
the same information as serializable messages, which would duplicate the
contract.

### Forwarding `PromptBackend`

A `PromptBackend` implementation could forward each `inline_select` call to a
remote frontend.
That leaks terminal menus across the boundary, whereas T-1hva7by already commits
to typed prompt kinds instead of `y/Y/n/N/p/r/e` keypresses.

### Forward terminal bytes

The turn loop could keep its printer and send the bytes it writes.
[RFD 027] rejects a PTY proxy on the same grounds.
A browser or chat frontend needs structured notification that a tool call
requires approval, which raw terminal bytes do not provide.

### Poll the stored conversation

`jp-serve-web` polls the stored conversation.
Responses then appear only after whole events are persisted, and there is no
channel for interactive prompts.

### Separate RFDs for output and prompts

Prompts could be extracted first, since T-1hetcnt only needs prompts.
However, output and prompts share one ordered stream because every prompt must
follow the output it refers to.
Keeping both in one design preserves that ordering contract, while the
implementation plan phases them into separately mergeable PRs.

## Non-Goals

- **Moving the turn loop out of `jp_cli`.** [RFD 026] covers that and builds on
  this contract.
- **A transport, or a turn loop in another process.** The messages are
  serializable, but transport and cross-process execution belong to [RFD 027].
- **Relaying messages to plugins.** Forwarding `jp_turn` messages over the
  plugin protocol is tracked separately in T-1hva7by and T-1hetcnt.
- **Changing conversation persistence.** The turn loop continues writing events
  through the conversation lock.
- **Multiple frontends per turn.** Attaching more than one frontend or joining
  an already-running turn is out of scope.
- **Changing non-interactive or JSON output behavior.** Non-interactive fallback
  policies ([RFD 049]) and `--format json` output remain unchanged.

## Risks and Open Questions

### `Amended` or a message per case

`Amended` covers a tool call that gains its formatted description, and any later
case where a stored event changes.
A dedicated message for the description is narrower and easier for a frontend to
act on.
The choice depends on how many events change after they are appended, which the
stream-change phase needs to audit.

### An unbounded queue

The turn does not wait for the frontend, so a frontend that stops reading allows
queued messages to grow without bound.
`assistant.request.max_response_bytes` bounds a single provider response, but
nothing bounds a turn with many tool calls.

### A closed set of activity kinds

A closed enum lets each frontend choose its own wording and icons, at the cost
of a contract change whenever a new activity kind is added.
Free-form labels avoid contract changes, but leave chat and browser frontends
with nothing structured to localize or style.

### The stream pause during an interrupt prompt

While an interrupt prompt is open, the turn loop pauses reading the provider
stream.
Preserving this pause keeps `continue` semantics intact, but a slow response
from a remote frontend increases the chance that the provider closes the idle
stream.

### RFD 026 and RFD 027

Both RFDs are in Discussion and assume `Printer` or `ResponseRenderer` crosses
the turn-loop boundary.
Both need updates to align with `jp_turn` before acceptance.

## Implementation Plan

Each phase preserves existing terminal output and can merge independently.

### Phase 1: Message types and two frontends

Add `jp_turn` with the message types.
Open the two message streams in the outer turn driver spanning turn preparation
(`TurnInputs::collect` and `TurnInputs::run`) and `run_turn_loop`, threading
them alongside existing parameters and emitting `Ended` from that driver on
every exit path (preparation failures, pre-commit interrupts, and loop
completion).
Add the terminal frontend task and the non-interactive frontend used for turns
started over the plugin protocol.

### Phase 2: Prompts

Send plugin approval, tool approval, tool question, result review, and model
choice as prompts.
Move `ToolPrompter` and plugin admission prompt rendering to the terminal
frontend.
Update turn-loop tests to respond with typed `Answer` values.
Depends on Phase 1.

### Phase 3: Interrupts

Add `Interrupt`, `Act`, `InterruptTaken`, and the interrupt prompt.
Move `InterruptHandler`, the signal handlers, `EditorBackend`, and the reply
draft to the terminal frontend, and replace `TurnInterrupts` with `Act`.
Depends on Phase 2.

### Phase 4: Activities and notices

Replace status regions (except the reasoning window) and direct notice writes
with `Activity` and `Notice` messages.
Depends on Phase 1.

### Phase 5: Stream changes

Send `Delta`, `Appended`, `Inserted`, `Amended`, `Retracted`, and `Discarded`.
Move `TurnView` and `ToolRenderer` to the terminal frontend, and remove
`Printer` from the turn-loop signature.
Update W-00dxyb6 and add glossary entries for frontend and prompt.
Depends on Phases 2 through 4.

## References

- [RFD 012]: `EventPart`, the content kinds a delta carries.
- [RFD 026]: agent loop extraction, which builds on this contract.
- [RFD 027]: client-server queries, whose protocol tables predate and should
  align with these messages.
- [RFD 045] and [RFD 092]: the signal router and interrupt escalation.
- [RFD 049]: non-interactive prompt policies.
- [RFD 077]: plugin binary admission policies and the approval store.
- [RFD 082]: inquiry recording.
- [RFD 088]: the editor service and inline reply widget.
- [RFD 091]: status regions.
- [RFD 096]: display sanitization for untrusted content.
- [RFD 097]: Event IDs.
- [RFD 109]: the JP MCP Server and the MCP Host role.
- [RFD 113]: the application and frontend capability split.
- T-1hva7by and T-1hetcnt: prompts over the plugin protocol.
- W-00dxyb6: the query stream pipeline architecture.
- `crates/jp_cli/src/cmd/query/turn_loop.rs`, `turn_start.rs`,
  `tool/coordinator.rs`, `tool/prompter.rs`, and `interrupt/handler.rs`: the
  terminal dependencies listed in Motivation.
- `prepare_turn` in `crates/jp_cli/src/cmd/plugin/dispatch.rs`: how a turn
  started over the plugin protocol runs.

[RFD 012]: 012-typed-llm-streaming-events.md
[RFD 026]: 026-agent-loop-extraction.md
[RFD 027]: 027-client-server-query-architecture.md
[RFD 045]: 045-layered-interrupt-handler-stack.md
[RFD 049]: 049-non-interactive-mode-and-detached-prompt-policy.md
[RFD 077]: 077-plugin-configuration-and-trust-policy.md
[RFD 082]: 082-unified-inquiry-event-recording.md
[RFD 088]: 088-unified-editor-service-and-inline-reply-widget.md
[RFD 091]: 091-printer-owned-status-region.md
[RFD 092]: 092-predictable-and-responsive-interrupt-escalation.md
[RFD 096]: 096-terminal-output-sanitization-for-untrusted-content.md
[RFD 097]: 097-stable-event-identifiers.md
[RFD 109]: 109-in-process-jp-mcp-server.md
[RFD 113]: 113-context-decomposition-for-invocation-and-workspace-scope.md
[RFD 157]: 157-multi-client-host-daemon.md
