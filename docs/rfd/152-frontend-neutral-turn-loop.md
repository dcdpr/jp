# RFD 152: Frontend-Neutral Turn Loop

- **Status**: Discussion
- **Category**: Design
- **Authors**: jp
- **Date**: 2026-12-24
- **Summary**: Replaces the printer, prompt backend, and signal handlers of the
  turn loop with typed messages to and from a frontend.

## Summary

The turn loop talks to its frontend through two streams of typed, serializable
messages.
Messages to the frontend report conversation stream changes, activity, and
prompts, and messages to the turn carry answers and interrupts.
Drawing output and asking the user belong to the frontend, of which the terminal
is one.

## Motivation

A turn started from `jp serve web` runs every tool configured with `run = "ask"`
without asking, and the browser shows nothing until the turn loop has persisted
a whole response.
The plugin host starts that turn with `Printer::sink()` as its output and
`interactive = false`, because the turn loop can only draw on, and ask at, the
terminal of the process it runs in.

The turn loop is tied to that terminal in four places:

- **Output.** `drive_turn` takes an `Arc<Printer>` and builds a `TurnView` and a
  `ToolRenderer` on it.
  Both hold terminal state, such as the markdown buffer, the reasoning-region
  shading, and the blank line owed between a tool result and the text after it.
- **Status.** The waiting indicator, model lookup, MCP startup, stream retry,
  reasoning window, tool preparation, and tool progress are status regions ([RFD
  091]) that the printer draws and ticks.
- **Prompts.** Tool approval, tool questions, result review, and model fallback
  go through `PromptBackend`, whose methods take a writer and return a key.
  The approval prompt is the menu `y/Y/n/N/p/r/e`.
- **Interrupts.** The turn loop registers handlers on the `SignalRouter` and
  shows the interrupt menu.
  A turn without a terminal has its interrupt actions forced to `stop`, and
  receives decided actions through `TurnInterrupts`.

Three things wait on removing that tie:

- A plugin frontend cannot stream a response or ask for a tool approval.
  `jp-serve-web` polls the stored conversation, and the chat bridge runs write
  tools unasked (T-1hetcnt).
- The turn loop cannot run in a different process from its frontend, which [RFD
  027] requires.
  [RFD 113] names "output and interaction inversion" as an RFD of its own, and
  [RFD 026] extracts the loop with `Printer` still in its signature.
- Tests of the turn loop answer prompts with menu keys, so they depend on how a
  prompt is drawn.

## Design

### What a user sees

At a terminal, `jp query` shows the same output, prompts, and interrupt menus.
The terminal frontend in `jp_cli` produces them from messages.

A turn started over the plugin protocol gets a frontend that discards output,
declines every prompt, and forwards the `interrupt` requests of the plugin.
Such a turn behaves like `jp query --no-interactive` with its output discarded.
Relaying the messages to the plugin is separate work (T-1hva7by) that uses the
message types defined here.

### Two message streams

```text
               TurnToFrontend, in order
┌───────────┐ ─────────────────────────▶ ┌──────────┐
│ turn loop │                            │ frontend │
└───────────┘ ◀───────────────────────── └──────────┘
               FrontendToTurn
```

| Family        | Direction   | Says                                                        |
| ------------- | ----------- | ----------------------------------------------------------- |
| Stream change | to frontend | The conversation stream gained or changed an event, or text |
|               |             | arrived for a part the provider is still streaming.         |
| Activity      | to frontend | What the turn is waiting on, from when it starts to when it |
|               |             | ends.                                                       |
| Notice        | to frontend | A line for the user that belongs to no event.               |
| Prompt        | to frontend | A question the turn needs answered, and later whether the   |
|               |             | turn stopped needing the answer.                            |
| Ending        | to frontend | How the turn ended.                                         |
| Answer        | to turn     | The answer to one prompt.                                   |
| Interrupt     | to turn     | The user wants to interrupt, with or without a decided      |
|               |             | action.                                                     |

```rust
/// Sent by a running turn to its frontend, in the order things happened.
pub enum TurnToFrontend {
    /// Text arrived for a response part the provider is still streaming.
    /// Provisional until the part is appended or discarded.
    Delta { index: usize, part: PartDelta },

    /// An event was added to the conversation stream.
    /// Carries the whole event, including one whose text arrived as deltas.
    Appended { id: EventId, event: ConversationEvent },

    /// An event the frontend has seen changed, as when a tool call gains the
    /// description its argument formatter produced.
    Amended { id: EventId, event: ConversationEvent },

    /// The parts still streaming were dropped, because the response is
    /// retried or continued. Their deltas describe nothing that is appended.
    Discarded,

    /// The turn started or stopped waiting on something.
    Activity(ActivityUpdate),

    /// A line for the user that belongs to no event, such as a provider
    /// notice or a truncated tool result.
    Notice(Notice),

    /// The turn needs an answer before it can go on.
    Prompt { id: PromptId, prompt: Prompt },

    /// The turn stopped needing the answer to a prompt.
    PromptClosed { id: PromptId },

    /// The turn took an interrupt to act on it.
    InterruptTaken { id: InterruptId },

    /// The turn finished, stopped, aborted, or failed. Nothing follows.
    Ended(TurnOutcome),
}

/// Sent by a frontend to a running turn.
pub enum FrontendToTurn {
    /// The answer to one prompt.
    Answer { id: PromptId, answer: Answer },

    /// The user asked to interrupt and has not said how.
    Interrupt { id: InterruptId },

    /// An interrupt whose action is decided: stop, abort, or reply.
    Act { id: InterruptId, action: InterruptAction },
}
```

### Stream changes

A `Delta` carries the same four kinds of content as `EventPart` ([RFD 012]):
message, reasoning, structured, and tool call.
When the event builder turns the parts at an index into an event, the turn sends
`Appended` with that event.

Every event the turn adds to the conversation stream reaches the frontend as
`Appended`: the request, a reply, tool call requests and responses, and
inquiries.
A frontend that reads the stored conversation and then follows the messages
holds the events a replay of the conversation shows.

`Amended` and `Appended` name an event by its Event ID ([RFD 097]).
After `Ended` with an aborted outcome, the events of the discarded cycle are not
in the stored conversation, and a frontend that keeps a transcript reads the
conversation again.

Messages carry content as the provider or tool produced it, with no styling and
no layout.
The frontend applies the `style.*` configuration and sanitizes what it displays
([RFD 096]).

### Activities

An activity has an ID, a kind, and a start and an end.

| Kind                 | Detail                                         |
| -------------------- | ---------------------------------------------- |
| Requesting           | The step the provider request is at.           |
| Resolving the model  | The model ID.                                  |
| Starting MCP servers | The servers still starting.                    |
| Retrying             | The attempt number and the delay.              |
| Preparing tool calls | The calls whose arguments are still streaming. |
| Running tool calls   | The calls that are running.                    |

The frontend owns the clock.
The turn sends the start, the end, and changes of detail, and never a tick.
A line a running tool writes to stderr travels as output of its activity.

The reasoning window ([RFD 091]) is not an activity.
It is how the terminal frontend draws reasoning deltas.

### Prompts

| Prompt        | Sent when                                  | Answers                               |
| ------------- | ------------------------------------------ | ------------------------------------- |
| Tool approval | The run mode of a call is `ask` or `edit`, | Run, with the arguments to use.       |
|               | and the user has not decided for the turn. | Skip, with an optional reason.        |
|               |                                            | Either can hold for the turn.         |
| Tool question | A tool asks a question routed to the user. | A value, or cancelled.                |
| Result review | The result mode of a call is `ask` or      | Deliver, skip, or replace with text.  |
|               | `edit`.                                    |                                       |
| Interrupt     | An `Interrupt` arrives and the configured  | While streaming: continue, reply with |
|               | action is `prompt`.                        | text, stop, abort.                    |
|               |                                            | While tools run: continue, respond    |
|               |                                            | with optional text, stop, restart.    |
| Model choice  | The provider does not serve the configured | One of the models it serves, or none. |
|               | model.                                     |                                       |

- **Answers are typed.** A prompt carries what is asked and the data to decide
  on.
  Keys, menus, the inline editor, and the external editor ([RFD 088]) belong to
  the frontend.
  Printing the arguments as JSON and editing them are terminal affordances that
  end in a run answer.
- **Any prompt can be declined.** The turn then resolves the prompt the way a
  turn started as non-interactive does, and such a turn sends no prompts.
  [RFD 049] proposes configurable policies for that case, and they apply to a
  declined prompt unchanged.
- **Prompts close.** `PromptClosed` tells the frontend to end a prompt whose
  answer the turn stopped needing, which is the closed prompt of the glossary.
- **Several prompts can be open.** The frontend answers them in any order, and
  the turn matches an answer by its prompt ID.
- **Secret questions are marked.** Neither side logs the answer to a tool
  question whose answer type is secret.

Recording stays in the turn loop.
It appends the `InquiryRequest` before it sends a tool question and the
`InquiryResponse` after the answer ([RFD 082]), and it keeps the decisions the
user asked to hold for the turn.
The turn loop also keeps the MCP Host role of [RFD 109].
It answers the interactions of the JP MCP Server and sends a prompt where a
person decides.

### Interrupts

The frontend owns signal handling.
The terminal frontend registers on the signal router ([RFD 045]), sends
`Interrupt` on Ctrl-C, and keeps the escalation ladder of [RFD 092].

On `Interrupt`, the turn applies the interrupt action configured for the phase
it is in, or sends an interrupt prompt.
While an interrupt prompt is open during streaming, the turn does not read the
provider stream, so continue resumes a stream that is still alive and continues
from the partial response otherwise.

`Act` carries an action that needs no prompt.
The turn sends `InterruptTaken` when it acts on an `Interrupt` or an `Act`, and
`Ended` refuses the ones it never took.
A reply is appended as a `ChatRequest` and reaches the frontend as `Appended`.

### Ordering and delivery

1. The frontend receives `TurnToFrontend` messages in the order the turn sent
   them.
2. The turn drops no message, except output lines of an activity when the
   frontend falls behind.
3. The turn sends a prompt after every message about what happened before it, so
   a frontend that handles messages in order shows a prompt below the output it
   refers to.
4. The turn does not wait for the frontend to draw.
   Only an open prompt holds the part of the turn that needs its answer.
5. Every message serializes.
   A message holds no writer, closure, or channel, and refers to an event, a
   tool call, or a prompt by ID.

### Ownership

| Terminal frontend                                | Turn loop                               |
| ------------------------------------------------ | --------------------------------------- |
| `Printer`, `TurnView`, `ToolRenderer`, status    | `TurnCoordinator` and the event builder |
| regions                                          |                                         |
| `PromptBackend`, `ToolPrompter`,                 | `ToolCoordinator`, the MCP Host role,   |
| `InterruptHandler`, the inline reply, the editor | decisions held for the turn             |
| Signal handlers and escalation                   | What an interrupt does in each phase    |
| Saving an unsent reply as the query draft        | Inquiry recording and conversation      |
|                                                  | writes                                  |

### Crate boundary

The message types are plain data.
They depend on `jp_conversation` and `jp_tool`, and on no crate that draws on or
reads from a terminal (`jp_printer`, `jp_inquire`, `jp_md`, `jp_term`).
They live in a crate of their own, `jp_turn`, because the turn loop, the
terminal frontend, and a relay in `jp_plugin` all read them.

## Drawbacks

- **A wide contract.** Every state the terminal shows needs a message, and a
  relay to plugins turns each one into protocol surface.
- **A large change to the densest code.** The turn loop, both coordinators, and
  their tests change.
  `turn_loop/tests.rs` alone is over 11,000 lines.
- **A channel where there was a call.** Finding why a line appeared takes
  reading both sides, and drawing that had to finish before a prompt relies on
  the ordering rule in place of a direct flush.
- **Text crosses twice.** A streamed part reaches the frontend as deltas and
  again inside the appended event.

## Alternatives

### A trait per concern

[RFD 026] proposes a `ResponseRenderer` trait beside `PromptBackend`.
Callbacks work in one process, but a turn loop in another process needs the same
information as messages, which makes the trait methods a second design of the
same contract.
Rejected.

### A `PromptBackend` that forwards

A backend could send each `inline_select` call to a remote frontend.
It would send terminal menus, and T-1hva7by already settles on typed prompt
kinds over the keys `y/Y/n/N/p/r/e`.
Rejected.

### Forward terminal bytes

The turn loop could keep its printer and send the bytes it writes.
[RFD 027] rejects a PTY proxy on the same grounds.
A browser or a chat needs to know that a tool call asks for approval, and bytes
do not say so.

### Poll the stored conversation

`jp-serve-web` does this.
A response then arrives one event at a time, and prompts have no path.

### One RFD for output and one for prompts

Prompts could move first, since T-1hetcnt only needs them.
Both halves share one ordered stream, and the rule that a prompt follows the
output it refers to spans them.
The phases below keep the two halves separately mergeable.

## Non-Goals

- **Moving the turn loop out of `jp_cli`.** [RFD 026] covers that and builds on
  this contract.
- **A transport, or a turn loop in another process.** The messages serialize.
  Nothing here sends them anywhere ([RFD 027]).
- **Relaying messages to plugins.** T-1hva7by and T-1hetcnt.
- **How the turn loop writes the conversation.** It keeps writing through the
  conversation lock.
- **More than one frontend per turn**, or joining a running turn.
- **Changing non-interactive behavior** ([RFD 049]) or the `--format json`
  output.

## Risks and Open Questions

### `Amended` or a message per case

`Amended` covers a tool call that gains its formatted description, and any later
case where a stored event changes.
A dedicated message for the description is narrower and easier for a frontend to
act on.
The choice depends on how many events change after they are appended, which the
stream-change phase has to count.

### An unbounded queue

The turn does not wait for the frontend, so a frontend that stops reading lets
messages pile up.
`assistant.request.max_response_bytes` bounds one response, and nothing bounds a
turn with many tool calls.

### A closed set of activity kinds

A typed kind lets a frontend choose its own wording and icon.
It also makes a new status row a contract change.
A free-form label is the alternative, and gives a chat or a browser nothing to
localize or style on.

### The stream pause during an interrupt prompt

The turn loop stops reading the provider stream because the terminal menu blocks
it.
Keeping the pause preserves what continue means, and a slow answer from a remote
frontend makes a dead stream more likely.

### RFD 026 and RFD 027

Both are in Discussion and describe `Printer` and `ResponseRenderer` crossing
the boundary this RFD draws.
They need revising against it before either is accepted.

## Implementation Plan

Each phase keeps terminal output unchanged and merges on its own.

### Phase 1: Message types and two frontends

Add `jp_turn` with the message types.
Pass the two streams into the turn loop beside its existing parameters, and send
`Ended`.
Add the terminal frontend task and the frontend for turns started over the
plugin protocol.

### Phase 2: Prompts

Send tool approval, tool question, result review, and model choice as prompts.
`ToolPrompter` moves to the terminal frontend.
Turn loop tests answer with typed answers.
Depends on Phase 1.

### Phase 3: Interrupts

Add `Interrupt`, `Act`, `InterruptTaken`, and the interrupt prompt.
`InterruptHandler`, the signal handlers, the editor, and the reply draft move to
the terminal frontend, and `TurnInterrupts` becomes `Act`.
Depends on Phase 2.

### Phase 4: Activities and notices

Replace the status regions, other than the reasoning window, and the notice
writes with messages.
Depends on Phase 1.

### Phase 5: Stream changes

Send `Delta`, `Appended`, `Amended`, and `Discarded`.
`TurnView` and `ToolRenderer` move to the terminal frontend, and `Printer`
leaves the turn loop signature.
Update W-00dxyb6 and add the glossary entries for the frontend and the prompt.
Depends on Phases 2 through 4.

## References

- [RFD 012]: `EventPart`, the content kinds a delta carries.
- [RFD 026]: agent loop extraction, which builds on this contract.
- [RFD 027]: client-server queries, whose protocol tables are a wire form of
  these messages.
- [RFD 045] and [RFD 092]: the signal router and interrupt escalation.
- [RFD 049]: the policy a declined prompt resolves to.
- [RFD 082]: inquiry recording.
- [RFD 088]: the editor service and inline reply widget.
- [RFD 091]: status regions.
- [RFD 096]: sanitizing untrusted content for display.
- [RFD 097]: Event IDs.
- [RFD 109]: the JP MCP Server and the MCP Host role.
- [RFD 113]: the application and frontend capability split.
- T-1hva7by and T-1hetcnt: prompts over the plugin protocol.
- W-00dxyb6: the query stream pipeline, which describes the code this changes.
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
[RFD 082]: 082-unified-inquiry-event-recording.md
[RFD 088]: 088-unified-editor-service-and-inline-reply-widget.md
[RFD 091]: 091-printer-owned-status-region.md
[RFD 092]: 092-predictable-and-responsive-interrupt-escalation.md
[RFD 096]: 096-terminal-output-sanitization-for-untrusted-content.md
[RFD 097]: 097-stable-event-identifiers.md
[RFD 109]: 109-in-process-jp-mcp-server.md
[RFD 113]: 113-context-decomposition-for-invocation-and-workspace-scope.md
