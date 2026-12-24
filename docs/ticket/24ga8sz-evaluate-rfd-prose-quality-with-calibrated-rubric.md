# Evaluate RFD prose quality with calibrated rubric

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: type=tracking

Evaluate the prose quality of published RFDs under `docs/rfd/` against the style
guide (`voice.toml`, `prose.toml`, and `rfd.toml`) to surface recurring
strengths, weaknesses, and benchmark documents.

## Batch protocol

Work through published RFDs in batches of 5, one batch per turn:

1. Read the 5 assigned RFDs in full, from top to bottom.
2. Append one comment per RFD to this ticket using the format below.
3. Reply in chat with only `done`.
   Do not summarize the RFDs or repeat your ratings in chat, so prior
   evaluations do not bias later batches once tool outputs and reasoning are
   cleared.

## Evaluation rules

Judge each RFD as a human engineer reading it for the first time, not as a regex
linter:

- **Prioritize readability and altitude over surface nits.** Weigh first-pass
  clarity, sentence flow, pacing, architectural altitude (goals and boundaries
  vs. implementation specs), repetition across sections, and strength of
  examples far more heavily than isolated punctuation or phrasing nits.
- **Do not checklist-hunt.** Do not fill your three Negatives with minor surface
  items (one `"This RFD"` opener, two colons, or proper-noun possessives like
  `JP's` or `comrak's`) when larger readability or structural issues exist.
  Mention surface habits (colon splicing, generic inanimate `'s` possessives,
  formal transitions) only when they are frequent enough to slow down reading,
  or when the RFD is otherwise a 5 and only minor polish remains.
- **Use the full 1 to 5 scale.** Avoid defaulting to 4.

## Rating rubric

- **5: Benchmark prose.** Effortless first-pass read with natural cadence, right
  architectural altitude, concrete examples, and negligible style friction.
  Worth holding up as a reference for other RFDs.
- **4: Strong, readable prose.** Clear and well-structured overall, with mild
  altitude drift, minor repetition, or localized style friction.
- **3: Mixed.** Solid ideas or structure, but noticeable prose friction slows
  reading (dense riddle prose, stacked contact clauses, heavy bolded lead-ins,
  implementation bleed, or multi-section repetition).
- **2: Hard to read.** Prose style or scope actively fights the reader
  (pervasive riddle prose, exhaustive implementation specs, or major bloat).
- **1: Poor.** Unclear, incoherent, or heavily padded throughout.

## Comment format

```markdown
RFD NNN: <title>

Rating: <1-5>

Summary: <thoughts on readability, altitude, flow, and craft, around 100 words>

Positives:
1. <single sentence, ideally under 10 words>
2. <single sentence, ideally under 10 words>
3. <single sentence, ideally under 10 words>

Negatives:
1. <highest-impact readability or structural issue, ideally under 10 words>
2. <single sentence, ideally under 10 words>
3. <single sentence, ideally under 10 words>
```

Rank Negatives by impact on a human reader.
Keep each positive and negative to a single sentence, ideally under 10 words.

## Plan

- [ ] Rate sampled or full published RFDs in batches of 5
- [ ] Group positive and negative findings into recurring patterns
- [ ] Review the 10 highest-rated RFDs chapter by chapter
- [ ] Review the 10 lowest-rated RFDs chapter by chapter
- [ ] Pick 5 benchmark RFDs for the prose style guide

## Comments

-----

- **From**: jp
- **Date**: 2026-12-17T22:03:36Z

RFD 001: The JP RFD Process

Rating: 4

Summary: RFD 001 reads smoothly from start to finish.
Its prose is direct, approachable, and well-paced, with concrete examples of
filenames, CLI commands, and metadata headers that make the process immediately
usable.
The main weakness is structural sprawl from later tooling additions.
Rules for deferred numbering, summary lines, and dependency gates repeat across
Lifecycle, Document Format, Metadata Header, Process, and Tooling, and the FAQ
duplicates answers already stated earlier in the document.
Splitting reference tables from process principles, or stating each rule once
and cross-referencing it, would tighten the document without losing clarity.

Positives:

1. Clear, direct prose with natural sentence rhythm throughout.
2. Concrete CLI, filename, and metadata examples ground every rule.
3. Principles and scope criteria give actionable guidance immediately.

Negatives:

1. Lifecycle, format, process, and FAQ sections repeat the same rules.
2. Bolted-on tooling details blur process principles with command reference.
3. FAQ answers duplicate rules already stated in earlier sections.

-----

- **From**: jp
- **Date**: 2026-12-17T22:03:36Z

RFD 002: Using LLMs in the JP Project

Rating: 5

Summary: RFD 002 is benchmark engineering prose.
Every section is tight, opinionated, and effortless to read on the first pass,
with natural rhythm and sharp distinctions across reading, research, editing,
writing, review, debugging, and coding.
It stays at the right policy altitude without slipping into vagueness or preachy
slogans, and it handles JP's own persona honestly.
The Guidelines Summary table makes the policy easy to scan later.
Only minor polish remains: the Determination section mostly restates the Summary
and Core Principle, and a couple of paragraphs open with bolded lead-in
sentences.

Positives:

1. Effortless, direct prose with strong, varied sentence rhythm.
2. Sharp distinctions between reading, editing, writing, and coding roles.
3. Scannable summary table makes policy lookups fast and clear.

Negatives:

1. Determination section mostly restates the Summary and Core Principle.
2. Guidelines table recaps prose advice without adding new detail.
3. Two paragraphs open with bolded lead-in sentences.

-----

- **From**: jp
- **Date**: 2026-12-17T22:03:36Z

RFD 003: JP-Assisted RFD Writing

Rating: 3

Summary: RFD 003 is easy to read at the sentence level, and its CLI usage
examples and contrast between knowledge, skills, and personas are genuinely
helpful.
However, heavy cross-section repetition slows the document down and pads a
single TOML config into 270 lines.
The skill's four parts are listed once and then re-explained across three
subsections, Why a Skill duplicates two of the three Alternatives, and the
rationale for attaching only RFD 001 appears in four different sections.
Stating each decision once and dropping the one-row Attachments table would make
this much sharper.

Positives:

1. Concrete CLI usage examples show every workflow clearly.
2. Clean contrast between knowledge, skill, and persona config layers.
3. Direct, plain sentences make individual paragraphs easy to scan.

Negatives:

1. Heavy repetition across Design, Why a Skill, and Alternatives.
2. Single-attachment rationale repeats across four separate sections.
3. One-row table and over-sectioning pad a small config change.

-----

- **From**: jp
- **Date**: 2026-12-17T22:03:36Z

RFD 004: Streaming Markdown Parser and Terminal Renderer in jp_md

Rating: 4

Summary: RFD 004 is a tight, well-scoped Decision RFD that gets straight to the
engineering trade-offs.
Its Context section explains streaming block segmentation, fenced code block
exceptions, and ANSI wrapping failures with clear cause and effect, and its
quality-goal priority ranking makes the design stance unmistakable.
The only real friction is mild repetition from the ADR structure: Decision
restates the two components and the comrak choice already covered in Context,
and Consequences repeats the unclosed-fence trade-off.
A brief example showing block boundaries or ANSI wrapping would also anchor the
explanation faster.

Positives:

1. Tight, focused Decision RFD with zero filler or bloat.
2. Clear cause-and-effect explanations of streaming and ANSI-wrapping
   constraints.
3. Honest trade-offs and explicit quality-goal priority ordering.

Negatives:

1. Decision and Consequences restate points already covered in Context.
2. Lacks a concrete example of block segmentation or ANSI wrapping.
3. Repeated colon splicing in Context slightly flattens sentence rhythm.

-----

- **From**: jp
- **Date**: 2026-12-17T22:03:36Z

RFD 005: First-Class Inquiry Events

Rating: 4

Summary: RFD 005 is clear, well-structured, and easy to follow from Motivation
through the phased Implementation Plan.
The before-and-after stream snippets establish the problem immediately, and the
Alternatives section gives real reasons for rejecting each option.
Its main drawback is altitude drift: Design includes full Rust method bodies for
`is_provider_visible` and `into_messages`, names internal functions and
deserializer structs, and spells out match-arm syntax in the implementation
phases.
Trimming implementation code down to public contracts and cutting repeated
examples (the stream snippet and parallel-interleaving note each appear twice)
would keep the document focused.

Positives:

1. Before-and-after stream examples make Motivation immediately clear.
2. Alternatives section evaluates concrete options with clear rejection reasons.
3. Phased implementation plan cleanly separates independent, mergeable work.

Negatives:

1. Design dips into implementation details with full method bodies.
2. Internal function names and match arms clutter high-level design.
3. Stream example and parallel-interleaving note repeat across sections.

-----

- **From**: jp
- **Date**: 2026-12-17T22:05:34Z

RFD 010: PTY Infrastructure and Interactive Tool SDK

Rating: 3

Summary: The prose is plain and easy to scan, and opening Design with a concrete
`GitTool` implementation gives readers an immediate picture of the SDK.
The main drag is altitude: Design includes full method bodies for `reader_loop`,
`PtyHandle`, `ProcessHandle`, and a 50-line JSON schema builder that read like
an implementation spec rather than an architectural boundary.
An internal contradiction also hurts trust, because the opening `GitTool`
snippet spawns `log` in a PTY while the later table assigns `log` to
`ProcessHandle`.
Repetition around the terminal emulator choice and settle timeout further
stretches the document.

Positives:

1. Leads Design with a concrete tool-author example.
2. Cleanly separates `jp_pty` from the tool SDK layer.
3. Plain, direct sentences make every section easy to scan.

Negatives:

1. Full method implementations bloat Design past architectural altitude.
2. `GitTool` code snippet contradicts the later `log` command table.
3. Emulator choice and settle timeout repeat across four sections.

-----

- **From**: jp
- **Date**: 2026-12-17T22:05:34Z

RFD 011: System Notification Queue

Rating: 4

Summary: This is a clear, well-paced design document that stays at the right
architectural altitude.
It defines the public event types without dumping method implementations, and
grounds the model with a producer table, TOML config snippets, and a concrete
example of the rendered Markdown block.
Alternatives are well argued, giving specific failure modes for each rejected
design.
The main weakness is repetition: delivery points and forced delivery for
`Critical` notifications are explained three times across adjacent Design
subsections.
Drawbacks also rely on bolded topic-sentence paragraphs instead of subheadings,
and the Summary opens with meta-framing.

Positives:

1. Stays at architectural altitude without full method bodies.
2. Concrete TOML snippets and rendered output ground the design.
3. Alternatives clearly state concrete failure modes for each option.

Negatives:

1. Delivery and forced-delivery rules repeat across three subsections.
2. Drawbacks use bolded topic-sentence paragraphs instead of subheadings.
3. Summary opens with meta-framing instead of the system behavior.

-----

- **From**: jp
- **Date**: 2026-12-17T22:05:34Z

RFD 012: Typed LLM Streaming Events

Rating: 5

Summary: This is a tight, effortless first-pass read that models how a
type-level refactoring RFD should be written.
Motivation opens with the current `Event` enum and a compact table mapping every
`EventKind` variant to its streaming validity, which makes the problem
unmistakable in seconds.
Design stays focused on the new enums, a clean `EventBuilder` translation table,
and a concise before-and-after provider comparison.
Alternatives, Non-Goals, and the phased plan are all proportional to the scope
with no cross-section repetition.
Only minor polish remains, such as replacing the meta-framing opener in Summary
and trimming the `TurnCoordinator` snippet.

Positives:

1. Opens Motivation with a table that proves the problem immediately.
2. Tight scope with crisp tables and concrete before-and-after snippets.
3. Effortless first-pass read with zero bloat or cross-section repetition.

Negatives:

1. Summary opens with meta-framing instead of the new design.
2. `TurnCoordinator` snippet borders on implementation code over contract.
3. Risks and Drawbacks rely on bolded bullet lead-ins.

-----

- **From**: jp
- **Date**: 2026-12-17T22:05:34Z

RFD 013: Named Query Templates

Rating: 3

Summary: The prose reads smoothly, and leading Design with CLI invocations, a
realistic TOML configuration, and clean schema tables makes the user experience
easy to picture.
However, internal contradictions across sections undermine confidence in the
spec.
The CLI section says passing `-%` with a query enables inline template mode,
while Internal Design and Phase 2 require `-%-` instead.
Similarly, the question schema table includes a `text` type that disappears from
the `QuestionType` enum, and Phase 1 references an undefined `TemplateTarget`
type.
Submit modes also repeat across three subsections, adding avoidable clutter.

Positives:

1. Leads Design with CLI examples and a realistic TOML config.
2. Clear, scannable schema tables document every config field.
3. Direct prose with natural pacing and concise Alternatives.

Negatives:

1. CLI section and Internal Design contradict on inline template syntax.
2. Schema table and Implementation Plan drift from the Rust types.
3. Submit modes repeat across three subsections of Design.

-----

- **From**: jp
- **Date**: 2026-12-17T22:05:34Z

RFD 014: Attachment Handler Guide

Rating: 5

Summary: As a Guide RFD, this document is crisp, scannable, and immediately
useful on the first pass.
It introduces CLI and TOML attachment syntax, uses simple ASCII diagrams to
contrast hierarchical and opaque URLs, and walks through the `Handler` trait,
registration, `Attachment`, and conventions without a wasted paragraph.
There is no bloat, no repetition, and no unnecessary implementation trivia.
Only minor details need polish: the `Handler` method list omits the `mcp:
Client` parameter shown in the trait signature, the ASCII URL blocks lack
language tags, and Summary opens with light meta-framing.

Positives:

1. Concise, scannable guide with zero filler or repetition.
2. ASCII URL diagrams make hierarchical versus opaque forms obvious.
3. Every section gives handler authors concrete, actionable conventions.

Negatives:

1. Trait description omits and never explains the `mcp` parameter.
2. URL diagram code blocks lack language tags.
3. Summary opens with meta-framing instead of the attachment system.

-----

- **From**: jp
- **Date**: 2026-12-17T22:05:34Z

RFD 015: Simplified Attachment Handler Trait

Rating: 3

Summary: The prose is direct and the Motivation does a good job explaining why
handlers were originally stateful and why eager loading failed in practice.
Showing the old and new `Handler` traits side by side makes the core
simplification clear right away.
The document loses altitude in `Handler registration`, which spends over 50
lines on mechanical `match self` delegation boilerplate and prints
`all_handlers()` twice in a row.
The Implementation Plan is a single flat bullet list rather than mergeable
phases, and it instructs contributors to update RFD 014 even though this RFD
supersedes it.

Positives:

1. Motivation clearly explains the original eager-loading trade-off.
2. Before-and-after `Handler` trait comparison makes the simplification obvious.
3. Short, direct sentences keep the argument easy to follow.

Negatives:

1. `BuiltinHandler` match boilerplate and duplicated `all_handlers()` bloat
   Design.
2. Implementation Plan is a flat bullet list without mergeable phases.
3. Plan tells contributors to update RFD 014 despite superseding it.

-----

- **From**: jp
- **Date**: 2026-12-17T22:07:30Z

RFD 050: Scripting Ergonomics for Conversation Management

Rating: 3

Summary: The prose is clean and direct, and the motivation frames the two
scripting gaps clearly.
However, the Design section opens with over 120 lines of internal clap trait and
wrapper plumbing (`CreateArgMode`, `ConfigArgMode`, `ConversationCreateOpts`)
before showing a single user-facing command or flag.
That inverted order forces a first-time reader through Rust argument-parsing
mechanics just to learn what `jp conversation new` and `--no-activate` do.
Once the document reaches CLI behavior, the examples, command summary table, and
alternatives are clear and well-reasoned, though Phase 2 also drops into exact
Rust match expressions.

Positives:

1. Motivation frames the two scripting primitives clearly.
2. Command behavior table summarizes activation and stdout rules cleanly.
3. Alternatives section genuinely evaluates both rejected approaches.

Negatives:

1. Design opens with 120 lines of internal clap plumbing.
2. User-facing commands and flags appear halfway through Design.
3. Implementation plan prescribes exact Rust code and review notes.

-----

- **From**: jp
- **Date**: 2026-12-17T22:07:30Z

RFD 051: Sub-Agent Workflows with Local Tools

Rating: 4

Summary: This guide reads smoothly and makes a strong case for composing
sub-agents from existing JP primitives.
The opening motivation and end-to-end demo immediately ground the workflow in
concrete tool calls and responses, and the annotated TOML and shell templates
are easy to follow.
The main drag is repetition across sections: subtree scoping and allowlist
controls are explained in the `jp_query` notes, summarized in a capability
table, and repeated again under Security, while the research-plan-implement flow
appears three times.
Tradeoffs relies on bolded topic-sentence paragraphs, and the Demo JSON keys
contradict the Tradeoffs note on JSON output stability.

Positives:

1. End-to-end demo makes the delegation workflow concrete immediately.
2. Annotated tool definitions and shell templates are easy to follow.
3. Opening motivation clearly explains context-window savings with sub-agents.

Negatives:

1. Security scoping rules repeat across three separate sections.
2. Research-plan-implement workflow is repeated in Motivation, Demo, and
   Workflows.
3. Demo JSON keys contradict the Tradeoffs note on output schema.

-----

- **From**: jp
- **Date**: 2026-12-17T22:07:30Z

RFD 052: Workspace Data Store Sanitization

Rating: 4

Summary: A clear, well-structured design that explains the corruption problem
and its user-facing recovery experience before diving into mechanics.
The five invariants, CLI warning mockups, and `TRASHED.md` template make the
behavior immediately concrete, and the Alternatives and Non-Goals sections draw
clean boundaries.
The main friction is implementation bleed inside Design: the document includes
the full `cli/lib.rs` call site with tracing macros, a complete
`validate_events_file` function body, and source line numbers.
It also repeats the `TombMap` persistence safety note and the lightweight
`events.json` validation mechanics across Motivation, Design, Drawbacks, and
Risks.

Positives:

1. Five numbered invariants define the sanitization contract crisply.
2. Warning mockups and `TRASHED.md` template ground the user experience.
3. Alternatives and Non-Goals draw clean crate and scope boundaries.

Negatives:

1. Design includes full call-site code, helper bodies, and line numbers.
2. `events.json` validation and `TombMap` safety repeat across four sections.
3. Drawbacks section uses bolded topic-sentence paragraphs instead of
   subheadings.

-----

- **From**: jp
- **Date**: 2026-12-17T22:07:30Z

RFD 053: Auto-Refresh Conversation Titles

Rating: 3

Summary: Individual sentences are clear and direct, and the TOML config snippet,
watermark eligibility table, and manual-title surface table explain the
user-facing rules well.
The document loses altitude in the Background task section, which reads like a
line-by-line Rust implementation spec naming `Arc<dyn LoadBackend>`, `RawEvent`
with `RawValue`, `select!` cancellation, `JoinSet::shutdown()`,
`ctx.term.args.persist`, and `Workspace::lock_conversation`.
Most of those symbols are then repeated in the Implementation Plan.
Locking and context-window truncation are also re-explained across multiple
sections, and Alternatives and Risks rely on bolded topic-sentence paragraphs
rather than subheadings.

Positives:

1. Watermark and manual-title tables make eligibility rules immediately clear.
2. Configuration snippet concisely documents defaults and disable values.
3. Legacy conversation handling and fork clamping edge cases are clear.

Negatives:

1. Background task section reads like a Rust implementation spec.
2. Locking and truncation mechanics repeat across three or more sections.
3. Alternatives and Risks use bolded topic-sentence paragraphs throughout.

-----

- **From**: jp
- **Date**: 2026-12-17T22:07:30Z

RFD 054: Split Conversation Config and Events

Rating: 5

Summary: Short, direct, and effortless to read on the first pass.
Motivation opens with the concrete pain of opening `events.json` and grepping
through thousands of lines of config, and Design immediately shows the
before-and-after directory layout.
Every section stays at the right architectural altitude, covering file
semantics, the `jp_conversation` to `jp_storage` boundary, transparent legacy
migration, and concurrent access without bloat or repetition.
Alternatives genuinely weigh the two obvious two-file options, Non-Goals set
crisp boundaries, and source pointers live cleanly in References.
Only tiny surface polish remains.

Positives:

1. Concrete before-and-after layout communicates the design immediately.
2. Stays concise at the right architectural altitude without repetition.
3. Alternatives and Non-Goals set crisp, well-reasoned boundaries.

Negatives:

1. Summary opens with "This RFD" meta-framing.
2. Design briefly names `pub(crate)` visibility and four internal filenames.
3. Storage section mentions the exact `BASE_CONFIG_FILE` constant definition.

-----

- **From**: jp
- **Date**: 2026-12-17T22:07:30Z

RFD 055: Tool Groups

Rating: 4

Summary: Clear, well-paced prose that leads with a concrete CLI pain point and
walks logically through group definitions, tool-side membership, `*` defaults,
exhaustive validation, and CLI flags.
Keeping internal Rust types out of Design and in a separate Implementation Notes
section preserves a strong user-facing altitude, and the worked `*` merge
example makes the merge-by-name rule easy to grasp.
The main weakness is terminology drift around tool toggling: Design frames rules
around `enable` while introducing an unlinked RFD 081 `allow_toggle` bullet, and
Phase 3 switches entirely to `allow_toggle`.
Merge-by-name rationale also repeats across four sections.

Positives:

1. Opens with a concrete CLI command showing the verbosity problem.
2. Worked `*` merge example makes merge-by-name rules immediately clear.
3. Keeps Rust types out of Design in Implementation Notes.

Negatives:

1. Design and Implementation Plan drift between `enable` and `allow_toggle`.
2. RFD 081 is cited twice without a link in References.
3. Merge-by-name rationale repeats across Design, Drawbacks, Risks, and Notes.

-----

- **From**: jp
- **Date**: 2026-12-17T22:08:49Z

RFD 070: Negative Config Deltas

Rating: 2

Summary: The opening motivation, CLI surface, and worked examples make `-C` easy
to grasp, and individual sentences read cleanly.
Beyond the intro, however, the document balloons to nearly 1,700 lines of
exhaustive implementation spec.
It cites source line numbers, enumerates all six iterator call sites, pastes
five full trait implementations, and lists every `Vec` and `IndexMap` field in
`AppConfig`.
Worse, a 300-line design spec for claim granularity sits buried under `Risks and
Open Questions`, and core rules on scoping, deleted files, and
`base_config.json` repeat three or four times across sections.
The scope and repetition actively fight a first-time reader.

Positives:

1. Motivation and CLI examples make `-C` immediately clear.
2. Worked examples walk through subtle overlap cases cleanly.
3. Sentence-level prose is direct and easy to parse.

Negatives:

1. Exhaustive implementation details bloat the document to 1,700 lines.
2. Core claim-granularity design sits buried inside Risks and Open Questions.
3. Scoping, deletion, and migration rules repeat across four sections.

-----

- **From**: jp
- **Date**: 2026-12-17T22:08:49Z

RFD 071: Conversation Archiving

Rating: 5

Summary: This RFD is a crisp, effortless first-pass read.
It opens with a concrete motivation, shows user-facing CLI commands and a
realistic confirmation prompt before touching internals, and keeps the storage
layout, backend traits, workspace methods, and CLI integration at the right
architectural altitude.
The alternatives section evaluates three real options cleanly without padding,
and the implementation plan splits cleanly into two mergeable phases.
Only minor polish remains: a few Rust module paths appear inline in user-facing
sections instead of References, the summary opens with "This RFD adds", and two
fenced code blocks omit language tags.

Positives:

1. User-facing CLI examples and prompt mockup lead the design.
2. Architectural altitude stays crisp across storage, workspace, and CLI.
3. Alternatives section evaluates three realistic designs without padding.

Negatives:

1. Internal Rust module paths appear inline in user-facing sections.
2. Summary opens with "This RFD adds" meta-framing.
3. Two fenced code blocks omit language tags.

-----

- **From**: jp
- **Date**: 2026-12-17T22:08:49Z

RFD 072: Command Plugin System

Rating: 3

Summary: The motivation is sharp, the JSON-lines protocol is well illustrated
with wire payloads and a runnable shell script, and the alternatives section
makes a clear case against thin dispatch, feature flags, and Wasm.
Sentence-level prose is direct and readable.
However, the document sprawls across nearly 1,500 lines covering protocol
framing, binary manifests, tool execution, registry caching, and trust policy.
Key routing precedence rules live inside Phase 5 of the implementation plan,
forcing the design section to cross-reference forward into it.
Official versus third-party install rules and manifest validation repeat across
several sections, and stray `<!-- end list -->` comments remain.

Positives:

1. Motivation clearly states the costs of built-in extensions.
2. Wire payloads and a complete shell plugin ground the protocol.
3. Alternatives section evaluates seven concrete approaches with clear
   trade-offs.

Negatives:

1. Core routing precedence rules live inside Implementation Plan Phase 5.
2. Install and manifest rules repeat across five different sections.
3. Single 1,500-line document bundles several separable plugin subsystems.

-----

- **From**: jp
- **Date**: 2026-12-17T22:08:49Z

RFD 073: Layered Storage Backend for Workspaces

Rating: 4

Summary: This is a clear, well-structured architectural RFD that reads smoothly
on the first pass.
The motivation grounds the problem with concrete method counts and cleanly
separates the three uses of `disable_persistence`.
Splitting `Storage` into four focused traits and showing before-and-after
workspace construction makes the boundary easy to follow, and the alternatives
and non-goals stay tight.
The main friction is localized repetition: the `--no-persist` backend mix is
explained five times, including a near-duplicate Rust snippet in `Ephemeral
Mode` and `Construction Pattern`.
Bolded topic-sentence paragraphs in pain points and drawbacks, plus a few
diff-style struct comments, add minor drag.

Positives:

1. Motivation grounds the problem with concrete method counts.
2. Four trait definitions and construction examples clarify the boundary.
3. Alternatives and non-goals stay concise and well reasoned.

Negatives:

1. Ephemeral `--no-persist` setup repeats five times with duplicate code.
2. Pain points and drawbacks rely on bolded topic-sentence paragraphs.
3. Design mixes current-state wording and diff-style struct comments.

-----

- **From**: jp
- **Date**: 2026-12-17T22:08:49Z

RFD 074: Eager Loading with Command-Declared Data Requirements

Rating: 4

Summary: The central insight that lazy loading solves a granularity problem with
timing lands immediately, and the rest of the document builds cleanly on it.
The command-requirements table and two-phase startup pipeline make the model
scannable, while the typed-handles section holds the right altitude by fixing
the promotion boundary without mandating a single type encoding.
Two habits slow down an otherwise strong read: Motivation introduces
`ConversationTarget::All` and `filter_needs` before Design defines them, and
target-resolution merging repeats across Design, the pipeline, and two Risks
subsections.
Design also mixes current-state `"currently"` framing with the target design.

Positives:

1. Motivation frames the granularity-versus-timing insight cleanly.
2. Command table and two-phase pipeline make the design scannable.
3. Typed handles fix the boundary without prescribing one encoding.

Negatives:

1. Target-resolution merging repeats across Design, pipeline, and Risks.
2. Design repeatedly mixes current-state framing with target behavior.
3. Motivation introduces design types before Design defines them.

-----

- **From**: jp
- **Date**: 2026-12-17T22:08:49Z

RFD 075: Tool Sandbox and Access Policy

Rating: 4

Summary: This RFD reads cleanly and stays at a strong architectural altitude.
Motivation lays out four concrete security gaps and positions the proposal
cleanly against RFD 076 and RFD 016.
Comparison tables for policy layers, default capabilities, platform mappings,
and `RunMode` composition make the design easy to scan without sinking into
implementation plumbing.
Two issues keep it from a 5: unescaped pipe characters break the Linux Landlock
mapping table into garbled rows, and platform limitations (`sandbox-exec`
deprecation, Landlock kernel versions, Windows filesystem gaps, and env
stripping) repeat three times across Design, Drawbacks, and Risks.

Positives:

1. Motivation names four concrete security gaps clearly.
2. Comparison tables make layer boundaries and defaults easy to scan.
3. Platform enforcement stays at a clean architectural altitude.

Negatives:

1. Unescaped pipes break the Linux Landlock mapping table.
2. Platform limitations repeat across Design, Drawbacks, and Risks.
3. Sensitive-path stderr warning contradicts the Non-Goals stderr claim.

-----

- **From**: jp
- **Date**: 2026-12-17T22:12:15Z

RFD 100: In-Repo Ticket Tracking

Rating: 4

Summary: RFD 100 reads smoothly and grounds its process proposal in concrete
repository pain points, like the 98-RFD corpus mixing short task notes with full
designs.
The comparison tables and realistic ticket example orient a first-time reader
immediately, and the prose stays direct and conversational throughout.
The main structural drag is the 160-line Labels subsection, which reads like a
detailed CLI and schema specification grafted onto a high-level process
document.
It breaks the pacing of an otherwise crisp RFD and repeats details later covered
under RFD Tracking Tickets.
A couple of post-RFD-102 edits also leave minor staleness around the retired
counter.

Positives:

1. Concrete motivation grounds the process in real repository pain.
2. Comparison tables and full ticket example orient readers immediately.
3. Plain, direct prose explains design trade-offs without padding.

Negatives:

1. The 160-line Labels subsection drifts into detailed CLI specification.
2. Labels and RFD Tracking Tickets repeat vocabulary configuration rules.
3. Post-RFD-102 edits leave stale references to the retired counter.

-----

- **From**: jp
- **Date**: 2026-12-17T22:12:15Z

RFD 101: Conversation Labels

Rating: 3

Summary: RFD 101 has a clear motivation, practical CLI and TOML examples, and
well-reasoned alternatives with concrete failure cases like the `--no-label
active` parsing ambiguity.
Its biggest problem is heavy repetition across Design subsections.
Rules such as direct `metadata.json` writes without a `ConfigDelta`,
single-target alias restrictions, and left-to-right precedence are restated
three or four times across eleven overlapping headings.
The document also drifts into implementation-spec altitude, including full Rust
structs with `#[setting]` attributes, exact warning strings, and internal
function calls.
Trimming the repeated restatements and internal code would cut a third of the
length and improve readability.

Positives:

1. Practical CLI and TOML examples clarify user behavior early.
2. Alternatives section backs rejections with concrete parsing failure cases.
3. Clear separation between configured label rules and resolved metadata.

Negatives:

1. Core rules repeat across eleven overlapping Design subsections.
2. Rust structs, attribute macros, and internal calls lower altitude.
3. Repetitive restatements bloat the document past 760 lines.

-----

- **From**: jp
- **Date**: 2026-12-17T22:12:15Z

RFD 102: Collision-Resistant Ticket Identifiers

Rating: 5

Summary: RFD 102 is a benchmark design document.
At roughly 200 lines, it communicates the entire proposal on the first pass with
zero filler.
The ASCII diagram of `T-02wt0kx`, the format table, and the before-and-after RFD
100 comparison carry most of the explanation visually, while the prose focuses
on non-obvious rationale like avoiding English prose collisions and ignoring
skewed future clocks.
Sentence flow is natural and crisp throughout.
Only minor polish remains: the implementation plan cites exact file line numbers
and a commit hash, and one bolded paragraph about the time-component contract
sits slightly out of place under filename storage.

Positives:

1. Effortless first-pass read with zero filler across 200 lines.
2. ASCII diagram and comparison tables explain the format immediately.
3. Concrete rationale covers edge cases like skewed clocks cleanly.

Negatives:

1. Implementation plan cites exact file line numbers and commits.
2. Time-component contract paragraph sits awkwardly under filename storage.
3. Summary opens with "This RFD replaces" meta-framing.

-----

- **From**: jp
- **Date**: 2026-12-17T22:12:15Z

RFD 103: Multi-Value Conversation Labels

Rating: 4

Summary: RFD 103 opens strongly by demonstrating why both single-valued
workarounds fail, then walks through the multi-value model with crisp CLI
examples, diff output, and JSON schemas.
The prose is direct, well-paced, and easy to follow on a first read.
The main drag is cross-section repetition: the two rejected workarounds reappear
verbatim in Alternatives, the `query`/`fork` flag removal tradeoff repeats
across three sections, and the `IndexSet`/`BTreeMap` rationale appears in both
Data model and Alternatives.
The Data model and Implementation Plan also dip into internal Rust types and
clap wrapper names, and a few bolded topic-sentence paragraphs interrupt flow.

Positives:

1. Motivation disproves both single-valued workarounds with concrete examples.
2. CLI snippets, diff output, and JSON schemas make behavior unmistakable.
3. Alternatives section uses clear subheadings and direct reasoning.

Negatives:

1. Workarounds, flag removal, and collection choices repeat across sections.
2. Data model and plan dip into internal clap details.
3. Several bolded topic-sentence paragraphs interrupt normal prose flow.

-----

- **From**: jp
- **Date**: 2026-12-17T22:12:15Z

RFD 104: Terminal Capability and Promptability Signals

Rating: 4

Summary: RFD 104 starts with a concrete failing pipeline (`jp conversation ls |
rg fix`) and maps the codebase's conflicting terminal signals in a clear table.
The design separates the four properties cleanly, explains the observable CLI
changes directly, and writes an unusually honest Risks section covering
`SIGTTIN` and pipe readers sharing a terminal.
The main weaknesses are altitude drift and localized structural friction.
The rename sweep counts sixteen sites across four named files, and the RFD 091
overlap dives into internal constructor shapes.
Drawbacks also uses five bolded topic-sentence paragraphs that restate points
already made in Design.

Positives:

1. Opens with a concrete failing pipeline and clear signal table.
2. Observable behavior section spells out user-visible CLI changes directly.
3. Risks section honestly examines `SIGTTIN` and shared-terminal pipe
   collisions.

Negatives:

1. Rename sweep and RFD 091 overlap drift into implementation inventory.
2. Drawbacks uses five bolded topic-sentence paragraphs repeating Design points.
3. `jp query | less` example conflicts with Risks' pager caveat.

-----

- **From**: jp
- **Date**: 2026-12-17T22:12:15Z

RFD 105: Mid-Conversation Operator Directives

Rating: 3

Summary: RFD 105 frames a subtle architectural boundary at the right altitude,
grounding the motivation in prompt-cache invalidation and replayed-reasoning
prefix checks while keeping provider wire formats out of `jp_conversation`.
Its main weakness is prose friction.
Compressed, riddle-like phrasing ("hands config changes in position", "yields
none", "folds nothing", "the provider's trade") forces frequent re-reading, and
colon splicing between independent clauses stacks up in Alternatives and Design.
Every section from Drawbacks through Implementation Plan relies on walls of
bolded topic-sentence paragraphs rather than subheadings or lists, and Design
repeatedly leans on "today" temporal framing to describe the target system.

Positives:

1. Motivation grounds the boundary in prompt caching and reasoning prefixes.
2. Clean architectural separation between `jp_conversation` and provider
   implementations.
3. Compact tables clarify state kinds and catalogue reproducibility tiers.

Negatives:

1. Compressed riddle-like phrasing forces frequent re-reading across sections.
2. Walls of bolded topic-sentence paragraphs replace subheadings and lists.
3. Repeated "today" framing and colon splicing clutter the Design section.

-----

- **From**: jp
- **Date**: 2026-12-18T04:53:38Z

RFD 120: Ephemeral Reasoning Window

Rating: 3

Summary: The first half reads well: the motivation frames the trade-off between
noisy scrollback and blind placeholders, and the terminal mockup and `display`
interaction table make the user-facing behavior immediately clear.
The second half drops sharply in altitude.
`Rendering path` turns into an internal implementation spec enumerating seven
renderer changes and roughly twenty private methods and fields, followed by an
exhaustive test checklist in Phase 3.
Post-implementation manual testing notes also leak into `Drawbacks` and `Risks`,
and the terminal resize behavior is explained twice.
Trimming internal method details would keep the strong design front and center.

Positives:

1. Terminal mockup shows the live window behavior immediately.
2. Interaction table clarifies every `display` and `window.rows` combination.
3. Motivation cleanly contrasts persistent scrollback against opaque
   placeholders.

Negatives:

1. Rendering section drops into a detailed internal implementation spec.
2. Manual testing notes from phase 3 clutter design sections.
3. Terminal resize artifacts are explained twice across sections.

-----

- **From**: jp
- **Date**: 2026-12-18T04:53:38Z

RFD 121: Changelog Fragments and Validation

Rating: 4

Summary: This RFD makes a convincing case for separating user-facing release
notes from developer commit messages, backed by a real commit example and
concrete fragment, breaking-change, and highlight snippets.
The format rules and closed directory layout are easy to follow on a first pass.
Two things slow the document down.
First, core rules repeat across sections: the seven fixed types, git rename
tracking, and wording-only edits each appear three times.
Second, `CI validation` dives into GitHub Actions event triggers, shell
commands, and concurrency groups, while Phase 4 embeds a full
path-classification spec better kept in repository docs.

Positives:

1. Real commit subject sharply illustrates the audience mismatch.
2. Concrete fragment and highlight examples make formats immediately clear.
3. Closed directory rules prevent silent omissions during release assembly.

Negatives:

1. Core format rules repeat across design and alternatives sections.
2. CI validation descends into GitHub Actions trigger mechanics.
3. Phase 4 embeds a full path-classification table in the plan.

-----

- **From**: jp
- **Date**: 2026-12-18T04:53:38Z

RFD 122: Release Pipeline

Rating: 4

Summary: Despite covering a multi-branch release pipeline, this RFD stays
readable and at the right architectural altitude.
The repository layout table, command reference, realistic rendered release
notes, upgrade guide, and JSON schema give a complete picture of how the pieces
fit together without drifting into internal Rust code.
The main friction is length and repetition.
Key invariants, such as deleting `changelog.d/` on release branches and deriving
credits from `main`, are restated across five or six sections.
The `Alternatives` section also stretches to fourteen bullets, diluting the
sharpest trade-offs, and a stray `<!-- end list -->` comment remains.

Positives:

1. Realistic rendered release notes and JSON model anchor the design.
2. Architectural altitude stays high without internal code clutter.
3. Repository layout and CI tables map the full lifecycle clearly.

Negatives:

1. Core branch and credit invariants repeat across many sections.
2. Fourteen alternatives bullets dilute the most important trade-offs.
3. Stray HTML comment artifact breaks formatting under cutting steps.

-----

- **From**: jp
- **Date**: 2026-12-18T04:53:39Z

RFD 123: Distributing the jp Binary

Rating: 5

Summary: This RFD is a crisp, effortless first-pass read at the right
architectural altitude.
It opens directly with the cost of compiling from source, shows the exact
release assets and install commands up front, and explains the `dist`
configuration without burying the reader in boilerplate.
Every section earns its space, from the `jp_cli` package rename migration to the
subtle GitHub `make_latest` edge case on parallel patch releases.
Only minor polish remains: the rename section lists individual internal files to
update, a cross-reference stacks two possessives (`[RFD 122]'s JP's CI
section`), and `Summary` opens with meta-framing.

Positives:

1. Concise scope keeps every section focused and fast to read.
2. Asset table and install commands establish user experience immediately.
3. Explains subtle `make_latest` and quarantine constraints without bloat.

Negatives:

1. Package rename section enumerates individual internal files to edit.
2. Double possessive cross-reference reads awkwardly in the packaging section.
3. Bolded lead-in bullets recur across all closing sections.

-----

- **From**: jp
- **Date**: 2026-12-18T04:53:39Z

RFD 124: Source-Mapped Markdown Rendering

Rating: 5

Summary: A benchmark technical RFD: short, concrete, and effortless to read from
start to finish.
The motivation states why text search fails on rendered Markdown and why
existing workspace renderers cannot supply byte offsets.
The design shows the exact HTML span output right away, defines the three span
types in a tight table, and backs its three comrak range adjustments with
empirical measurements across 403 repository files.
Alternatives use clean subheadings rather than bolded lead-in walls, and scope
boundaries are explicit.
Only minor polish remains, such as a single-phase implementation plan heading
and a `"This RFD adds"` opener.

Positives:

1. Concrete HTML span example explains the contract immediately.
2. Empirical corpus table validates every comrak range adjustment.
3. Clean subheadings in alternatives keep trade-offs scannable.

Negatives:

1. Single-phase implementation plan heading adds unnecessary hierarchy.
2. Summary opens with `"This RFD adds"` meta-framing.
3. Unlinked browser prototype aside interrupts client-side mapping flow.

-----

- **From**: jp
- **Date**: 2026-12-18T04:53:39Z

RFD 125: Configured Model Details per Provider

Rating: 4

Summary: This RFD is focused, direct, and easy to follow.
The motivation grounds the feature in concrete vLLM and cloud-provider gaps, and
the design leads with realistic TOML configuration, a clear field table, and a
four-step precedence list.
Calling out the `--cfg KEY=VALUE` dotted-key limitation with a working JSON
workaround is practical and honest.
Two minor issues keep it below benchmark level: the vLLM request-builder gaps
(`min_tokens`, `max_tokens`, and `can_disable`) are repeated across `Provider
Overlay`, `Risks`, and `Implementation Plan`, and the plan dips into internal
merge types and test cases.
`Alternatives` also uses bolded topic-sentence paragraphs.

Positives:

1. Concrete vLLM and Cerebras examples anchor the motivation.
2. Four-step precedence list makes field resolution unambiguous.
3. Explicitly documents the dotted-key `--cfg` limitation and workaround.

Negatives:

1. Repeats vLLM request-builder gaps across three separate sections.
2. Implementation plan names internal merge wrappers and test cases.
3. Alternatives section uses bolded topic-sentence paragraphs instead of
   subheadings.

-----

- **From**: jp
- **Date**: 2026-12-18T04:58:29Z

RFD 140: Browser Frontend for the Review Engine

Rating: 3

Summary: Clear, direct sentences and helpful phone and desktop wireframes make
individual paragraphs easy to parse, and the motivation grounds the work in
concrete terminal friction.
The main drag is altitude: the Design section reads like a functional
specification rather than an architectural proposal, prescribing exact pixel
offsets, DOM reparenting, `sessionStorage` fields, Escape-key precedence, and UI
copy strings.
Dense multi-sentence bullets with bolded lead-ins dominate `Mobile First`,
`Review Page`, and `Commenting`, while key behaviors repeat across `Mobile
First`, `Commenting`, and `Polling`.
Trimming implementation mechanics and splitting dense bullets into subsections
would make this much faster to scan.

Positives:

1. Phone and desktop ASCII wireframes clarify layout immediately.
2. Concrete terminal examples ground the motivation clearly.
3. Individual sentences are plain, direct, and easy to parse.

Negatives:

1. Design sinks into pixel offsets, DOM reparenting, and copy specs.
2. Long bolded bullet paragraphs create dense walls of text.
3. Mobile, commenting, and polling sections repeat the same behaviors.

-----

- **From**: jp
- **Date**: 2026-12-18T04:58:29Z

RFD 141: Conversations Resolve from Their Stored Config

Rating: 4

Summary: A crisp, well-structured Decision RFD that explains a subtle config bug
without losing the reader.
The table mapping each value type to its current fill behavior makes the
inconsistency immediately obvious, and the brief evolution timeline explains how
piecemeal fixes produced it.
The Decision and Consequences sections stay focused, honest about tradeoffs, and
well paced, and the Alternatives each make a real argument in one short
paragraph.
The only real friction comes from long internal test names and Rust function
paths embedded directly in prose sentences, plus a brief current-state detour
inside the Decision section.

Positives:

1. Value-type comparison table makes the config inconsistency obvious
   immediately.
2. Evolution timeline explains the problem without bloat or blame.
3. Alternatives and Consequences are concise, concrete, and honest.

Negatives:

1. Long inline test names interrupt reading flow in Consequences.
2. Internal Rust symbol paths clutter high-level Decision prose.
3. Single resolver mixes current-state diagnosis into the Decision section.

-----

- **From**: jp
- **Date**: 2026-12-18T04:58:29Z

RFD 142: Scoped Config Sources

Rating: 5

Summary: Benchmark design prose that stays effortless to read from start to
finish.
Opening Design with five annotated CLI examples and a compact syntax table
establishes the mental model before introducing grammar rules or edge cases.
The rationale for asymmetric defaults between file sources and `WORKSPACE` is
explained with concrete failure modes rather than hand-waving, and the
Alternatives and Risks sections weigh real tradeoffs at the right architectural
altitude.
Only minor polish remains: two temporal references slip into Design, bolded
lead-ins slightly crowd `Claims and revert`, and the `WORKSPACE` default
rationale echoes lightly across subsections.

Positives:

1. Annotated CLI examples and grammar tables establish syntax immediately.
2. Asymmetric default rationale uses concrete failure modes, not hand-waving.
3. Architectural altitude stays disciplined across Design, Alternatives, and
   Risks.

Negatives:

1. Two temporal references slip into the Design section.
2. Bolded lead-in bullets crowd the Claims and revert subsection.
3. The `WORKSPACE` default rationale repeats lightly across subsections.

-----

- **From**: jp
- **Date**: 2026-12-18T04:58:29Z

RFD 143: Content Blocks in the Conversation Stream

Rating: 3

Summary: The underlying structure is sound: concrete JSON examples clearly
contrast the string and array forms, and compact tables map out compatibility,
placeholders, and provider delivery.
However, the prose style repeatedly slows reading.
Sentences lean on compressed phrasing, stacked contact clauses, and vague
stand-ins like `"a build"`, `"what it cannot represent"`, and `"where it has
none"`, forcing second passes to resolve subjects.
Temporal `"today"` framing pervades the Design section instead of describing the
target behavior directly.
Rewriting the compressed sentences with plain technical nouns and cutting
current-state contrasts from Design would substantially improve readability.

Positives:

1. JSON examples clearly contrast the string and array forms.
2. Compact tables organize compatibility, placeholders, and edit rules well.
3. Implementation phases sequence cross-RFD dependencies cleanly.

Negatives:

1. Compressed riddle prose and contact clauses force frequent rereading.
2. Pervasive `today` framing clutters the target Design section.
3. Vague stand-ins like `a build` obscure the actual actor.

-----

- **From**: jp
- **Date**: 2026-12-18T04:58:29Z

RFD 144: Stored Conversation Format Compatibility

Rating: 5

Summary: Benchmark prose for a Decision RFD.
The Context section opens with the concrete multi-version Git workflow and uses
a four-row table to expose the exact silent-drop hazard in `events.json`.
Seven numbered rules present the policy cleanly, pairing compact tables with the
`format` JSON entry and the exact user-facing upgrade error.
Sentences flow naturally with plain technical nouns, concrete actors, and zero
implementation bloat.
Only small gaps keep it from perfection: alternatives like version numbers or
strict deserialization are tucked into prose rather than explored in an
Alternatives section, and Consequences relies on bolded lead-in bullets.

Positives:

1. Context table exposes the silent-drop hazard on first reading.
2. Seven numbered rules state policy clearly with zero bloat.
3. Concrete JSON and error examples ground the `format` entry.

Negatives:

1. No dedicated Alternatives section explores rejected compatibility strategies.
2. Consequences and rule 5 rely on bolded lead-in bullets.
3. Rule 6 hardcodes three in-flight RFDs that will age.

-----

- **From**: jp
- **Date**: 2026-12-18T04:58:29Z

RFD 145: Built-in add_attachment Tool

Rating: 3

Summary: The proposal is well motivated by real screenshot workflows, and `What
the user sees` opens cleanly with TOML config, JSON tool arguments, and terminal
output.
However, the prose suffers from compressed phrasing and awkward contact clauses
(`"A file the grants do not allow"`, `"What it means for every tool"`, `"A
declaration that a recorded resource names"`) that force frequent rereading.
Key constraints, such as attachment listing behavior, single-file limits, and
directory-level grants, repeat across Design, Drawbacks, Alternatives, and
Non-Goals.
A stray `<!-- end list -->` HTML comment also sits in the middle of the
access-grants section.

Positives:

1. Concrete screenshot workflows establish the motivation immediately.
2. Opening TOML, JSON, and terminal snippets show usage clearly.
3. Alternatives section thoroughly evaluates ten realistic design options.

Negatives:

1. Compressed phrasing and contact clauses force frequent second passes.
2. Core constraints repeat across Design, Drawbacks, Alternatives, and
   Non-Goals.
3. Stray `<!-- end list -->` artifact appears in the access section.

-----

- **From**: jp
- **Date**: 2026-12-18T05:00:16Z

RFD 148: Images in Tool Call Responses

Rating: 4

Summary: Clear, grounded design document that motivates the problem through a
concrete browser-screenshot workflow and stays at the right architectural
altitude.
The provider and Anthropic limit tables, JSON metadata snippet, and explicit
error and placeholder formats make the contract easy to follow on a first pass.
Most paragraphs read directly and cleanly.
A few sentences stumble on compressed contact clauses, and some boundaries (no
resizing, the 5 MB vs 10 MiB split, compaction owning retention) repeat across
Design, Drawbacks, Alternatives, and Non-Goals.
Drawbacks, Non-Goals, and Risks also lean heavily on bolded lead-in bullets
instead of subheadings or plain lists.

Positives:

1. Browser screenshot motivation makes the problem immediately concrete.
2. Provider and limit tables clarify complex delivery rules cleanly.
3. Concrete error and placeholder snippets anchor the design contract.

Negatives:

1. Core boundaries repeat across Design, Drawbacks, Alternatives, and Non-Goals.
2. Compressed contact clauses occasionally slow down first-pass reading.
3. Bolded lead-in bullets dominate Drawbacks, Non-Goals, and Risks.

-----

- **From**: jp
- **Date**: 2026-12-18T05:00:16Z

RFD 149: Shared Content Model

Rating: 4

Summary: Well-structured design proposal with a clear crate-boundary motivation
and helpful tables mapping MCP types, message placement, and crate dependencies.
The document stays at an appropriate architectural altitude, focusing on
ownership, serialization contracts, and why questions do not belong in
`ContentBlock`.
First-pass readability is solid overall, though localized friction shows up in
Design: several `"today"` temporal references leak current-state framing into
the target design, and a few compressed clauses and pronoun references force a
second read.
Phase 1 of the implementation plan also gets dense with `jp_tool`
type-dependency mechanics.

Positives:

1. Tables map MCP types and crate dependencies cleanly.
2. Motivation frames the crate-coupling problem clearly and directly.
3. Design stays focused on types, boundaries, and serialization contracts.

Negatives:

1. Repeated `"today"` phrasing leaks current-state framing into Design.
2. Compressed clauses and pronoun references occasionally force a reread.
3. Bolded lead-in bullets recur across Motivation, Drawbacks, and Risks.

-----

- **From**: jp
- **Date**: 2026-12-18T05:00:16Z

RFD 150: Delegated Review

Rating: 3

Summary: Thorough design with strong concrete artifacts: the Terminology
section, CLI transcript, JSON records, prompt mockup, and Surfaces table make a
complex multi-actor workflow understandable.
However, prose style creates steady reading friction throughout.
Stacked contact clauses without `that` or `which`, long multi-clause sentences,
and relentless inanimate `'s` possessives (`a review's files`, `the pass's Ended
record`, `the proposal's number`) force frequent backtracking.
Design also drifts toward an implementation spec by enumerating UI button copy,
polling behavior, HTTP payloads, and prompt headings inline, while Drawbacks,
Alternatives, Non-Goals, and Risks rely on dense bolded-lead-in bullets.

Positives:

1. Terminology section and Surfaces table clarify the multi-actor workflow.
2. Concrete CLI, JSON, and prompt examples ground the design.
3. Alternatives section evaluates rejected designs with real tradeoffs.

Negatives:

1. Stacked contact clauses and long sentences slow first-pass reading.
2. Heavy inanimate `'s` possessives create steady phrasing friction.
3. Design drifts into detailed UI copy and endpoint specs.

-----

- **From**: jp
- **Date**: 2026-12-18T05:00:16Z

RFD 151: Config Merging Is Associative

Rating: 5

Summary: Benchmark Decision RFD that earns every line.
The summary states the invariant directly in two sentences, and Context
immediately proves the failure with a compact six-row table covering every
mergeable type.
Explaining why append defaults hid the bug gives the reader the mental model in
a single paragraph.
Decision states the algebraic law, clarifies that equality is on resolved
configs, and connects it to the existing delta laws without implementation
bleed.
Consequences are concrete, scannable, and honest.
The only minor friction is a dense three-part sentence listing root causes and
compact table notation without a brief key.

Positives:

1. Six-row table proves the associativity bug immediately and concretely.
2. Crisp, effortless prose stays at the exact right altitude.
3. Short length packs complete rationale with zero repetition.

Negatives:

1. Root-causes sentence packs three parenthetical clauses into one line.
2. Compact table notation lacks a brief legend for readers.
3. Context includes a minor colon splice between independent clauses.

-----

- **From**: jp
- **Date**: 2026-12-18T05:00:16Z

RFD 153: Production Code Does Not Panic

Rating: 5

Summary: Benchmark Decision RFD with natural cadence, clear structure, and sharp
engineering judgment.
Context motivates the rule with concrete failure modes on main and worker
threads, catalogues Rust's implicit panic paths, and synthesizes five real-world
Rust projects into one coherent principle.
Decision presents a crisp four-level preference hierarchy, backed by a concrete
`never!` example, clear marker and recovery rules, and honest Consequences
covering verbosity and the `always-assert` dependency.
First-pass readability is effortless throughout.
Minor polish items are light repetition of how `never!`/`always!` behave in
debug versus release builds and rollout ticket references that will age.

Positives:

1. Prior-art synthesis turns five Rust references into one principle.
2. Four-level rule hierarchy makes panic decisions immediately actionable.
3. Natural sentence cadence makes the whole document effortless reading.

Negatives:

1. Debug-versus-release behavior of `never!` repeats across four sections.
2. Enforcement names rollout tickets and lints that may age.
3. Context and Recovery lean on bolded lead-in bullet items.
