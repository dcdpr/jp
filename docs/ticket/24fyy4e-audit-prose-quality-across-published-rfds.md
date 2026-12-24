# Audit prose quality across published RFDs

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: type=tracking

Audit the prose quality of every published RFD under `docs/rfd/` against the
current style guide (`voice.toml`, `prose.toml`, and `rfd.toml`) to surface
recurring patterns and select benchmark documents.

## Batch protocol

Work through all published RFDs in batches of 5, one batch per turn:

1. Read the 5 assigned RFDs in full, from top to bottom.
2. Append one comment per RFD to this ticket using the exact format below.
3. Reply in chat with only `done`.
   Do not describe the RFDs or repeat your ratings in the reply, so earlier
   evaluations stay out of the conversation history once tool outputs and
   reasoning are cleared between turns.

## Comment format

```markdown
RFD NNN: <title>

Rating: <1-5>

Summary: <brief thoughts on the RFD's prose quality, around 100 words>

Positives:
1. <single sentence, ideally under 10 words>
2. <single sentence, ideally under 10 words>
3. <single sentence, ideally under 10 words>

Negatives:
1. <single sentence, ideally under 10 words>
2. <single sentence, ideally under 10 words>
3. <single sentence, ideally under 10 words>
```

Keep each positive and negative to a single sentence, ideally under 10 words.
Grade on a 1 to 5 scale against the current prose style guide.

## Plan

- [ ] Rate all published RFDs in batches of 5
- [ ] Group positive and negative findings into recurring patterns
- [ ] Review the 10 highest-rated RFDs chapter by chapter
- [ ] Review the 10 lowest-rated RFDs chapter by chapter
- [ ] Pick 5 benchmark RFDs for the prose style guide

## Comments

-----

- **From**: jp
- **Date**: 2026-12-17T21:30:59Z

RFD 001: The JP RFD Process

Rating: 4

Summary: Clear, practical process prose that explains the RFD lifecycle without
filler or hedging.
Imperative steps, tables, CLI snippets, and the ASCII state diagram make the
document easy to scan and follow.
Sentences vary naturally in length and use plain verbs throughout.
The main blemishes against the style guide are meta-framing in the summary
("This document establishes..."), several colon-spliced independent clauses,
inanimate possessives ("the body's Summary", "the RFD's tracking ticket"), and a
bolded topic-sentence paragraph under Templates.
Later sections also repeat tooling and architecture explanations already covered
earlier.

Positives:

1. Imperative steps make the process easy to follow.
2. Concrete tables, diagrams, and CLI snippets anchor every section.
3. Plain verbs and direct phrasing avoid filler and hedging.

Negatives:

1. Summary opens with meta-framing instead of the process itself.
2. Several independent clauses are spliced with colons.
3. Later sections repeat earlier tooling and architecture explanations.

-----

- **From**: jp
- **Date**: 2026-12-17T21:30:59Z

RFD 002: Using LLMs in the JP Project

Rating: 4

Summary: Strong, human, opinionated prose with a clear voice and natural rhythm.
The summary leads directly with the policy instead of meta-framing, and every
subsection states a concrete rule with plain reasoning.
The values list, usage guidelines, anti-patterns, and summary table are concise
and free of AI tells or hedging.
A few style-guide rules slip: two paragraphs open with bolded topic sentences
("You own what you ship.", "Self-review is essential."), and several independent
clauses are joined with colons.
The final Determination section mostly repeats Core Principle without adding new
guidance.

Positives:

1. Summary leads directly with the policy without meta-framing.
2. Direct, opinionated voice reads cleanly with varied sentence length.
3. Concise subsections and summary table make guidelines easy to scan.

Negatives:

1. Two paragraphs open with bolded topic sentences.
2. Several independent clauses are spliced with colons.
3. The Determination section largely repeats Core Principle.

-----

- **From**: jp
- **Date**: 2026-12-17T21:30:59Z

RFD 003: JP-Assisted RFD Writing

Rating: 3

Summary: Straightforward and readable, with concrete CLI usage examples and
crisp alternatives, non-goals, and risks.
The design section explains why a skill fits better than a persona or knowledge
config in plain terms.
However, the summary opens with meta-framing ("This RFD proposes..."), and the
document repeats itself across subsections: the skill's four parts are listed
once, then restated across Extended Skills, Attachments, and System Prompt
Sections, while Relationship to RFD 002 echoes Motivation.
Usage examples rely on bolded lead-in labels instead of subheadings, and several
sentences splice independent clauses with colons.

Positives:

1. Realistic CLI examples show how the skill composes.
2. Alternatives, non-goals, and risks are concise and direct.
3. Design clearly contrasts skills, personas, and knowledge configs.

Negatives:

1. Summary opens with meta-framing instead of the skill itself.
2. Subsections repeat the skill components and RFD 002 rationale.
3. Usage examples use bold lead-ins instead of subheadings.

-----

- **From**: jp
- **Date**: 2026-12-17T21:30:59Z

RFD 004: Streaming Markdown Parser and Terminal Renderer in jp_md

Rating: 4

Summary: Tight, concrete technical prose that explains a focused architectural
decision without padding.
The summary leads with the system, and the context section opens directly with
the streaming constraint and walks through concrete failure modes and
trade-offs.
Every sentence carries technical weight, and the consequences section states
real maintenance costs honestly.
Against the current style guide, the main recurring habits are frequent colon
splices between independent clauses (five in Context and Decision) and repeated
inanimate possessives ("comrak's AST", "comrak's line wrapper", "Buffer's
self-consistency").
The summary's second sentence also slips into meta-framing ("This RFD
records...").

Positives:

1. Context opens directly with the concrete streaming constraint.
2. Trade-offs and failure modes are explained with clear specifics.
3. Consequences state real maintenance costs without hedging.

Negatives:

1. Independent clauses are frequently spliced with colons.
2. Inanimate possessives appear repeatedly across Context and Consequences.
3. The second summary sentence slips into meta-framing.

-----

- **From**: jp
- **Date**: 2026-12-17T21:30:59Z

RFD 005: First-Class Inquiry Events

Rating: 4

Summary: Well-structured design prose that grounds the motivation in concrete
before-and-after event streams and a scannable design goals table.
Alternatives, drawbacks, and non-goals are concise and direct, with clear
reasoning for rejecting each option.
Several style-guide details need cleanup: the summary opens with meta-framing
("This RFD proposes..."), the design includes full method bodies instead of
staying at the interface level, and an inline parenthetical notes a later
amendment instead of using a TIP callout.
A few colon splices and inanimate possessives ("Thread's four public fields",
"the tool's ToolCallRequest") also recur.

Positives:

1. Before-and-after event streams make the motivation immediately clear.
2. Design goals table and alternatives are concise and direct.
3. Drawbacks and risks state concrete trade-offs without hedging.

Negatives:

1. Summary opens with meta-framing instead of the behavior.
2. Design includes full method implementations instead of public interfaces.
3. Colon splices and inanimate possessives appear across several sections.

-----

- **From**: jp
- **Date**: 2026-12-17T21:33:04Z

RFD 010: PTY Infrastructure and Interactive Tool SDK

Rating: 3

Summary: Clear, practical design prose that opens with a concrete
`InteractiveTool` example and a clean crate layout.
Drawbacks, alternatives, and risks address real Unix PTY trade-offs directly
without hedging or AI filler.
Against the style guide, the design section drops too deep into implementation
details, including full method bodies for `reader_loop`, `PtyHandle`,
`to_schema`, and `ProcessHandle`.
Meta-framing ("This RFD introduces/provides/adopts") appears across four
sections.
Bolded topic-sentence paragraphs recur across Terminal emulation, Drawbacks, and
Alternatives, alongside frequent inanimate possessives ("JP's tool system", "the
tool's schema") and em dashes inside code comments.

Positives:

1. Design opens with a concrete `InteractiveTool` usage example.
2. Drawbacks and risks state Unix PTY trade-offs honestly.
3. Crate layout and comparison table make architecture scannable.

Negatives:

1. Design includes full method implementations instead of public interfaces.
2. Bolded topic-sentence paragraphs recur across Drawbacks and Alternatives.
3. Meta-framing and inanimate possessives appear throughout the document.

-----

- **From**: jp
- **Date**: 2026-12-17T21:33:04Z

RFD 011: System Notification Queue

Rating: 4

Summary: Well-structured design prose that stays at the interface level instead
of dumping method bodies.
Concrete examples anchor every section: realistic TOML configuration, a
producers table, and the exact fallback Markdown output.
Alternatives and risks are concise and explain concrete trade-offs without
hedging.
The main style-guide issues are meta-framing in the summary ("This RFD
introduces..."), frequent colon and semicolon splices between independent
clauses, and bolded topic-sentence paragraphs in Drawbacks and Alternatives.
Em dashes also appear inside code comments and the Markdown example, and
delivery mechanics repeat slightly across Delivery points and Notification
lifecycle.

Positives:

1. Design stays at the interface level without implementation boilerplate.
2. Concrete TOML, table, and Markdown examples clarify behavior immediately.
3. Alternatives and risks state concrete trade-offs without hedging.

Negatives:

1. Summary opens with meta-framing instead of the queue itself.
2. Colon and semicolon splices recur across almost every section.
3. Bolded drawback paragraphs and code-comment em dashes break style.

-----

- **From**: jp
- **Date**: 2026-12-17T21:33:04Z

RFD 012: Typed LLM Streaming Events

Rating: 4

Summary: Tight, focused design prose with no padding or hedging.
Motivation opens directly with the current `Event` enum and a crisp variant
table that makes the coupling problem obvious at a glance.
The `EventBuilder` translation table and before-and-after provider snippets
communicate the change cleanly, and alternatives and non-goals stay sharp.
Against the style guide, the summary and two body sections use meta-framing
("This RFD replaces/changes/affects...").
Inanimate possessives recur across sections ("`ConversationEvent`'s metadata
map", "a tool call's `id`"), alongside a couple of colon and semicolon splices.

Positives:

1. Motivation table makes the coupling problem immediately obvious.
2. Before-and-after snippets and translation table explain changes clearly.
3. Alternatives, drawbacks, and non-goals are concise and direct.

Negatives:

1. Summary and body sections open with RFD meta-framing.
2. Inanimate possessives recur across Design, Risks, and Implementation Plan.
3. Independent clauses are occasionally spliced with colons or semicolons.

-----

- **From**: jp
- **Date**: 2026-12-17T21:33:04Z

RFD 013: Named Query Templates

Rating: 3

Summary: User-first design prose that leads with CLI invocations, interactive
picker behavior, and annotated TOML before moving to internal types.
Schema tables make every config field easy to scan, and alternatives and
non-goals are direct and free of filler.
Several style-guide and consistency issues pull the score down.
The summary opens with meta-framing ("This RFD introduces..."), colon splices
appear throughout, and References cites an approximate line number.
More importantly, Design contradicts itself: CLI Changes uses bare `-%` with a
query for inline templates, while Query Command Changes requires `-%-`, and
`QuestionType` omits `text`.

Positives:

1. Design leads with CLI usage before internal types.
2. Annotated TOML and schema tables make config scannable.
3. Alternatives, non-goals, and risks are concise and direct.

Negatives:

1. Design contradicts itself on inline template flag syntax.
2. Summary uses meta-framing and references cite line numbers.
3. Colon splices and inanimate possessives recur across sections.

-----

- **From**: jp
- **Date**: 2026-12-17T21:33:04Z

RFD 014: Attachment Handler Guide

Rating: 4

Summary: Short, practical guide that explains the attachment system cleanly with
no filler, hedging, or AI tells.
Concrete CLI and TOML snippets, ASCII diagrams for hierarchical versus opaque
URLs, and an imperative Conventions list make it easy to scan and apply.
Every section earns its space and stays focused on what a handler author needs.
Against the current style guide, the summary opens with meta-framing ("This
guide describes..."), four sentences splice independent clauses with colons, and
two phrases use inanimate possessives ("the URL's scheme", "Each handler's
scheme").

Positives:

1. ASCII diagrams clarify hierarchical and opaque URL forms immediately.
2. Short sections and imperative conventions make guidance scannable.
3. Plain, direct prose stays completely free of filler.

Negatives:

1. Summary opens with meta-framing instead of the system.
2. Four sentences splice independent clauses with colons.
3. Two phrases use inanimate possessives for URLs and handlers.

-----

- **From**: jp
- **Date**: 2026-12-17T21:33:04Z

RFD 015: Simplified Attachment Handler Trait

Rating: 3

Summary: Direct, concise problem statement that explains why stateful handlers
add complexity without benefit, backed by a clean before-and-after trait
comparison.
Alternatives and non-goals are crisp, and the TIP callout to RFD 065 fits well.
However, Design pads out with nearly fifty lines of repetitive `BuiltinHandler`
match boilerplate and repeats `all_handlers()` twice instead of staying at the
interface level.
Meta-framing ("This RFD reduces/addresses/simplifies...") appears in four
sections, three consecutive paragraphs open with bolded lead-ins, and the
Implementation Plan is a flat bullet list instead of mergeable phases.

Positives:

1. Motivation explains the stateful-handler trade-off clearly and concisely.
2. Before-and-after trait snippets show the simplification immediately.
3. Alternatives and non-goals are direct without any filler.

Negatives:

1. Design dumps repetitive `BuiltinHandler` boilerplate and duplicates
   `all_handlers()`.
2. Meta-framing and bolded topic-sentence paragraphs recur across sections.
3. Implementation Plan is a flat checklist without mergeable phases.

-----

- **From**: jp
- **Date**: 2026-12-17T21:34:21Z

RFD 050: Scripting Ergonomics for Conversation Management

Rating: 3

Summary: Direct technical prose backed by concrete CLI examples, a crisp command
behavior table, and well-scoped alternatives and non-goals.
Motivation frames the two scripting gaps clearly without filler or hedging.
However, Design leads with internal Rust structs and trait bounds before showing
the user-facing `conversation new`, `conversation fork`, and `--no-activate`
interfaces.
Meta-framing ("This RFD makes/adds/restricts/provides...") appears across five
sections, and four paragraphs open with bolded topic sentences.
Frequent colon and semicolon splices, inanimate possessives ("JP's ID format",
"the conversation's base config"), and an em dash with "today" inside a doc
comment further pull the prose off the style guide.

Positives:

1. Motivation frames both scripting problems clearly and concretely.
2. CLI examples and command summary table make behavior scannable.
3. Alternatives, non-goals, and phased plan stay concise and direct.

Negatives:

1. Design leads with Rust internals before user-facing CLI commands.
2. Meta-framing and bolded topic-sentence paragraphs recur across sections.
3. Colon splices, inanimate possessives, and a doc-comment em dash appear.

-----

- **From**: jp
- **Date**: 2026-12-17T21:34:21Z

RFD 051: Sub-Agent Workflows with Local Tools

Rating: 4

Summary: Practical, engaging guide anchored by a realistic refactoring demo with
concrete tool calls, responses, and token-budget figures.
TOML definitions, shell templates, and scoping tables make every configuration
boundary easy to follow and audit without filler or hedging.
Against the style guide, Summary and Prerequisites open with meta-framing ("This
guide walks through/assumes..."), and seven paragraphs in Security and Tradeoffs
open with bolded topic sentences.
Em dashes appear inside three bash comments, inanimate possessives recur
throughout ("the main agent's context", "the workspace's `config.toml`"), and
subtree scoping is explained three times across adjacent sections.

Positives:

1. Realistic demo with token counts makes the value immediately clear.
2. Concrete TOML definitions, shell templates, and tables anchor guidance.
3. Tradeoffs state real process and token costs honestly.

Negatives:

1. Bolded topic-sentence paragraphs dominate the Security and Tradeoffs
   sections.
2. Shell script comments use em dashes and non-standard note blocks.
3. Subtree scoping rules repeat across three separate sections.

-----

- **From**: jp
- **Date**: 2026-12-17T21:34:21Z

RFD 052: Workspace Data Store Sanitization

Rating: 4

Summary: Concrete, well-structured design prose that grounds motivation in real
corruption scenarios and existing issues.
The invariants list, terminal warning snippets, `TRASHED.md` template, and
pseudocode make the behavior unambiguous, while Alternatives, Non-Goals, and the
phased Implementation Plan are crisp and direct.
A few style-guide rules slip: Summary opens with meta-framing ("This RFD
introduces..."), Motivation and Design cite a source line number
(`workspace/lib.rs:222`), and Design includes full function bodies for
`validate_events_file` and the CLI call site.
Both Drawbacks paragraphs open with bolded topic sentences, and several
independent clauses are spliced with colons or semicolons.

Positives:

1. Warning logs, `TRASHED.md` template, and pseudocode clarify behavior
   immediately.
2. Alternatives, non-goals, and phased plan are crisp and well-scoped.
3. Direct prose states performance and concurrency risks without hedging.

Negatives:

1. Summary uses meta-framing and body sections cite source line numbers.
2. Design includes full helper and call-site implementations instead of
   interfaces.
3. Drawbacks use bolded topic-sentence paragraphs and semicolon splices.

-----

- **From**: jp
- **Date**: 2026-12-17T21:34:21Z

RFD 053: Auto-Refresh Conversation Titles

Rating: 4

Summary: Thorough, clear design prose that leads with annotated TOML
configuration and supports every rule with scannable tables and JSON prompt
examples.
The background pipeline, cancellation handling, and lock interactions are
explained cleanly without filler or hedging.
Against the style guide, all four Alternatives paragraphs and all three Risks
paragraphs open with bolded topic sentences.
Em dashes appear in Rust doc comments, inanimate possessives recur across nearly
every section ("the fork's turn count", "the title model's context window"), and
the second summary sentence slips into meta-framing ("This RFD adds...").
Several independent clauses are also spliced with colons or semicolons.

Positives:

1. Design leads with annotated TOML config and scannable behavior tables.
2. Concurrency, cancellation, and lock interactions are explained with clarity.
3. Phased implementation plan and test matrix are concrete and mergeable.

Negatives:

1. Bolded topic-sentence paragraphs fill the Alternatives and Risks sections.
2. Inanimate possessives and colon splices recur throughout Design.
3. Rust doc comments contain em dashes and minor implementation bleed.

-----

- **From**: jp
- **Date**: 2026-12-17T21:34:21Z

RFD 054: Split Conversation Config and Events

Rating: 4

Summary: Tight, focused design prose with no filler, hedging, or structural
bloat.
Motivation states the inspection problem in a few concrete sentences, the
before-and-after directory layout communicates the change at a glance, and the
API section stays strictly at public method signatures without dumping
implementation code.
Drawbacks, Alternatives, Non-Goals, and the single-phase Implementation Plan are
short and direct.
Only minor style-guide blemishes keep it from a 5: Summary and Non-Goals use
meta-framing ("This RFD moves..."), three phrases use inanimate possessives
("The conversation's creation time", "the first element's `delta` field"), and
two sentences splice independent clauses with semicolons.

Positives:

1. Tight, zero-filler prose stays concise from start to finish.
2. Before-and-after directory layout and public signatures clarify the design.
3. Backward compatibility, alternatives, and non-goals are crisp and direct.

Negatives:

1. Summary and Non-Goals open with RFD meta-framing.
2. Three phrases use inanimate possessives for conversations and elements.
3. Two sentences splice independent clauses with semicolons.

-----

- **From**: jp
- **Date**: 2026-12-17T21:34:22Z

RFD 055: Tool Groups

Rating: 4

Summary: Clear, user-first design prose that opens Motivation with a concrete
CLI command and walks through TOML definitions, merge examples, and `enable`
interaction tables cleanly.
Alternatives, Non-Goals, and the three-phase Implementation Plan are concise and
free of hedging or filler.
Against the style guide, Summary and Non-Goals use meta-framing ("This RFD
introduces...", "Groups in this RFD..."), and both Drawbacks and Risks open with
bolded topic-sentence paragraphs.
Colon and semicolon splices recur across Motivation and Design alongside
inanimate possessives ("the tool's effective `groups` array").
Design also mixes `enable` with RFD 081's `allow_toggle` terminology without
linking RFD 081 in References.

Positives:

1. Concrete CLI command in Motivation makes the problem obvious.
2. Annotated TOML merge examples and interaction tables clarify semantics.
3. Alternatives, non-goals, and phased plan stay sharp and focused.

Negatives:

1. Summary uses meta-framing and Drawbacks and Risks use bolded lead-ins.
2. Colon splices, semicolon splices, and inanimate possessives recur in Design.
3. Terminology shifts between `enable` and unlinked RFD 081 `allow_toggle`.

-----

- **From**: jp
- **Date**: 2026-12-17T21:36:29Z

RFD 070: Negative Config Deltas

Rating: 2

Summary: Sentence-level prose is clear and avoids hype, and the CLI examples in
the Motivation and Examples sections make tricky layering interactions easy to
follow.
However, at nearly 1,700 lines, the document reads like an exhaustive
implementation spec rather than a high-level design RFD.
It cites exact source line numbers, includes full Rust trait implementations,
and inventories every `Vec` and `IndexMap` field in `AppConfig`.
Core rules repeat across Design, Examples, Drawbacks, Risks, and Implementation
Plan.
Smaller style issues also recur throughout: meta-framing in the summary,
inanimate possessives, bolded topic-sentence paragraphs, formal transitions
(`Accordingly`, `Therefore`), and untagged code blocks.

Positives:

1. Motivation opens with concrete, realistic CLI layering examples.
2. Worked examples clarify subtle multi-invocation revert interactions.
3. Sentence-level prose is direct and free of marketing filler.

Negatives:

1. Document balloons to 1,700 lines of implementation specification.
2. Inline source line numbers and full trait implementations clutter prose.
3. Core scoping rules repeat across five different sections.

-----

- **From**: jp
- **Date**: 2026-12-17T21:36:29Z

RFD 071: Conversation Archiving

Rating: 4

Summary: This is a tight, well-scoped RFD that stays readable from start to
finish.
It leads Design with annotated CLI examples, a realistic confirmation mockup, a
keyword table, and a storage tree before touching traits or workspace internals.
Drawbacks, Alternatives, and Non-Goals are concise and honest, with no filler or
hype.
Only minor style issues keep it from a five: the summary opens with "This RFD
adds", two code blocks lack language tags, a few inline Rust module paths appear
in prose instead of References, and two paragraphs open with bolded topic
sentences.
Occasional inanimate possessives and `Consequently` also slip in.

Positives:

1. Design leads with annotated CLI examples and terminal output.
2. Document stays concise, focused, and free of implementation bloat.
3. Alternatives and Drawbacks state real trade-offs without padding.

Negatives:

1. Summary opens with "This RFD adds" meta-framing.
2. Terminal mockup and directory tree code blocks lack language tags.
3. Inline module paths and bolded topic sentences appear in Design.

-----

- **From**: jp
- **Date**: 2026-12-17T21:36:29Z

RFD 072: Command Plugin System

Rating: 3

Summary: The prose is clear, concrete, and grounded in real motivation, naming
the web server dependency bloat and a real bootstrap bug.
User experience comes first, backed by realistic CLI transcripts, JSON protocol
payloads, a runnable bash plugin script, and strong Alternatives and Risks
sections.
The main weakness is scope: at nearly 1,500 lines, the document bundles protocol
design, embedded manifests, tool calls, command groups, registry distribution,
and trust policy into one file that would read better split across RFDs.
Recurring style nits include "This RFD introduces" meta-framing, frequent
inanimate possessives, colon splicing between independent clauses, and leftover
`<!-- end list -->` comments.

Positives:

1. Motivation cites concrete dependency costs and a real bug.
2. Runnable bash script and JSON payloads ground the protocol.
3. Alternatives and Risks examine real security and operational trade-offs.

Negatives:

1. Document spans 1,500 lines by bundling several distinct topics.
2. Colon splicing and inanimate possessives recur throughout the prose.
3. Summary uses meta-framing and leftover HTML list comments appear.

-----

- **From**: jp
- **Date**: 2026-12-17T21:36:29Z

RFD 073: Layered Storage Backend for Workspaces

Rating: 3

Summary: The RFD makes a clear, concrete case for replacing `Option<Storage>`,
backing its motivation with the exact branching behaviors and the three distinct
roles of `disable_persistence`.
Trait sketches stay at the public interface level, and the before-and-after
construction snippets show the architectural shift cleanly.
Alternatives, Non-Goals, and the phased implementation plan are direct and well
structured.
Style issues hold the prose back: six paragraphs in Motivation and Drawbacks
open with bolded topic sentences, the summary uses "This RFD replaces"
meta-framing, inanimate possessives recur frequently, and tell words like
`serves` and mid-sentence `therefore` appear in key explanations.

Positives:

1. Motivation catalogs concrete branching failures and three flag roles.
2. Code snippets stay focused on public traits and construction.
3. Alternatives and Non-Goals draw clear architectural boundaries.

Negatives:

1. Six paragraphs open with bolded topic sentences.
2. Summary uses meta-framing and inanimate possessives recur frequently.
3. Mid-sentence `therefore` and `serves` weaken otherwise direct prose.

-----

- **From**: jp
- **Date**: 2026-12-17T21:36:30Z

RFD 074: Eager Loading with Command-Declared Data Requirements

Rating: 4

Summary: This RFD explains an internal architecture shift with clarity and
restraint.
The motivation frames lazy loading cleanly as a granularity problem solved with
timing, and the command-requirements table makes the design scannable at a
glance.
Notably, the typed-handle section stays at the goal level instead of
over-prescribing a single Rust encoding.
Alternatives, Non-Goals, and Risks are concise and grounded in real performance
trade-offs.
Minor style nits remain: the summary opens with "This RFD replaces", Drawbacks
uses a bolded topic-sentence paragraph, inline file paths appear in prose, and
inanimate possessives plus one `Accordingly` transition show up occasionally.

Positives:

1. Motivation frames the core problem concisely and directly.
2. Command requirements table makes the design immediately scannable.
3. Typed-handle section fixes the goal without over-prescribing implementation.

Negatives:

1. Summary opens with "This RFD replaces" meta-framing.
2. Inline source file paths clutter prose outside References.
3. Inanimate possessives, one `Accordingly`, and a bolded paragraph appear.

-----

- **From**: jp
- **Date**: 2026-12-17T21:36:30Z

RFD 075: Tool Sandbox and Access Policy

Rating: 4

Summary: The RFD motivates OS-level sandboxing with concrete attack paths and a
real `jp init` warning, then maps policies cleanly across macOS, Linux, and
Windows.
Five compact comparison tables and realistic TOML and SBPL examples make the
design easy to scan, and platform limitations are stated plainly.
Several small issues keep it from a five: unescaped pipes break the Landlock
mapping table, the summary opens with "This RFD enforces", inanimate possessives
appear throughout, and `sandbox-exec` deprecation plus Windows filesystem gaps
repeat across Design, Drawbacks, and Risks.
Even with those flaws, the writing is direct, honest, and well scoped.

Positives:

1. Motivation grounds the threat model in concrete failure modes.
2. Comparison tables and TOML examples make platform mappings scannable.
3. Platform limitations and fallback behavior are stated honestly.

Negatives:

1. Unescaped bitwise pipes break the Linux Landlock markdown table.
2. Summary uses "This RFD enforces" meta-framing and inanimate possessives.
3. Deprecation and Windows limitations repeat across three sections.

-----

- **From**: jp
- **Date**: 2026-12-17T21:38:01Z

RFD 100: In-Repo Ticket Tracking

Rating: 4

Summary: RFD 100 reads clearly on the first pass.
The motivation grounds the proposal in concrete repository numbers rather than
abstractions, and the comparison tables separate RFDs, tickets, and boards
cleanly.
Annotated markdown and TOML examples show the format before explaining edge
cases.
The prose stays direct, present-tense, and free of hedging or AI filler.
A few rough edges remain: the Summary opens with "This document establishes"
meta-framing, the Labels section drifts into implementation details like
individual assistant tool parameters, and several sentences rely on colon
splicing, inanimate possessives, or a bolded topic-sentence paragraph in
Alternatives.

Positives:

1. Motivation uses concrete repository counts and file sizes.
2. Tables cleanly contrast RFDs, tickets, and boards.
3. Annotated markdown and TOML snippets ground the format.

Negatives:

1. Summary opens with meta-framing instead of behavior.
2. Labels section drifts into assistant tool implementation details.
3. Alternatives opens with a bolded topic-sentence paragraph.

-----

- **From**: jp
- **Date**: 2026-12-17T21:38:01Z

RFD 101: Conversation Labels

Rating: 4

Summary: RFD 101 opens cleanly by describing the feature directly without
meta-framing and leads Design with realistic CLI and TOML examples.
The user-facing behavior, rule shapes, and rejected alternatives are well argued
and concrete.
Its main weakness is length and repetition: several subsections restate the same
facts about skipping `ConfigDelta` and mutating only named keys.
The design also leaks implementation details such as `#[setting(...)]`
attributes, `ConversationLoadRequest::config_conversation`, and exact clap
parsing helpers.
Minor style slips include mid-sentence `therefore`, `Accordingly`, inanimate
possessives, and an em dash inside a Rust doc comment.

Positives:

1. Summary leads directly with system behavior, no meta-framing.
2. Design opens with realistic CLI and TOML examples.
3. Alternatives evaluate rejected designs with concrete failure cases.

Negatives:

1. Several subsections repeat the same persistence rules.
2. Design includes Rust attributes and internal helper names.
3. Prose uses formal transitions like `Accordingly` and `therefore`.

-----

- **From**: jp
- **Date**: 2026-12-17T21:38:01Z

RFD 102: Collision-Resistant Ticket Identifiers

Rating: 4

Summary: RFD 102 is concise, direct, and easy to scan.
The motivation states the worktree and commit-immutability problem in two short
paragraphs without padding.
The ASCII layout diagram, format reference table, and Before/After table make
the changes to RFD 100 obvious at a glance, and the drawbacks state exact
collision odds honestly.
A few style rules slip: the Summary opens with "This RFD replaces" meta-framing,
one paragraph uses a bolded topic sentence, and the Implementation Plan embeds
source file line numbers (`config.mts:188`, `ticket-shared.mjs:29,157`)
alongside frequent inanimate possessives.

Positives:

1. ASCII diagram and tables explain the format immediately.
2. Motivation states the coordination problem without filler.
3. Drawbacks quantify collision odds and trade-offs plainly.

Negatives:

1. Summary opens with "This RFD replaces" meta-framing.
2. Implementation Plan cites exact source line numbers.
3. Design includes a bolded topic-sentence paragraph.

-----

- **From**: jp
- **Date**: 2026-12-17T21:38:01Z

RFD 103: Multi-Value Conversation Labels

Rating: 4

Summary: RFD 103 presents a clear design with strong motivation, concrete
examples, and well-reasoned alternatives.
The CLI diff output, JSON schemas, and method table make the user-facing and API
changes easy to follow without reading source code.
However, the prose breaks several style rules repeatedly.
The Summary opens with "This RFD extends" meta-framing, multiple design
paragraphs open with bolded topic sentences, and mid-sentence `therefore`
appears three times alongside frequent inanimate possessives (`key's set`,
`rule's value`, `command's own output`).
Phase 2 of the Implementation Plan also drops into internal clap wrapper names
and switch constants.

Positives:

1. Motivation shows concretely why both workarounds fail.
2. CLI diff and JSON examples clarify output formats.
3. Alternatives weigh each rejected design with real trade-offs.

Negatives:

1. Multiple paragraphs open with bolded topic sentences.
2. Summary uses "This RFD extends" meta-framing.
3. Mid-sentence `therefore` and inanimate possessives recur throughout.

-----

- **From**: jp
- **Date**: 2026-12-17T21:38:01Z

RFD 104: Terminal Capability and Promptability Signals

Rating: 4

Summary: RFD 104 opens with the exact failing pipeline (`jp conversation ls | rg
fix`) and uses compact tables to untangle three conflated signals into four
clear properties.
The startup precedence rules, observable behavior changes, and risks around
pipes and background process groups are thorough and honest.
The prose loses points on recurring style habits: every Drawbacks paragraph
opens with a bolded topic sentence, mid-sentence `therefore` appears four times,
and inanimate possessives are dense throughout.
The "rename sweep" section also pulls a file-by-file binding inventory into
Design rather than keeping it architectural.

Positives:

1. Motivation opens with the exact failing shell pipeline.
2. Tables cleanly separate conflated signals into four properties.
3. Risks honestly cover pipe collisions and background groups.

Negatives:

1. Every Drawbacks paragraph uses a bolded topic sentence.
2. Design includes a file-by-file variable rename inventory.
3. Mid-sentence `therefore` and inanimate possessives appear frequently.

-----

- **From**: jp
- **Date**: 2026-12-17T21:38:01Z

RFD 105: Mid-Conversation Operator Directives

Rating: 3

Summary: RFD 105 explains a subtle architectural boundary clearly and grounds
its motivation in concrete CLI commands, prompt-cache misses, and
replayed-reasoning checks.
The core model and provider rules are well structured.
Its prose, however, violates several style guide rules heavily.
Bolded topic-sentence paragraphs dominate Design, Drawbacks, Alternatives,
Risks, and Implementation Plan.
Every Alternative splices clauses with `Rejected: ...`, and several lines slip
into compressed or oblique phrasing ("yields none", "hands them to providers in
position", "That is the provider's trade").
Inline Rust snippets also carry redundant doc comments on self-explanatory
fields.

Positives:

1. Motivation names concrete commands and hosted API costs.
2. Provider append rules are clear and well ordered.
3. Tables summarize operator state and tool catalogue tiers.

Negatives:

1. Bolded topic-sentence paragraphs dominate five major sections.
2. Alternatives repeatedly splice independent clauses after colons.
3. Compressed phrasing and redundant field comments hurt readability.

-----

- **From**: jp
- **Date**: 2026-12-17T21:40:01Z

RFD 120: Ephemeral Reasoning Window

Rating: 4

Summary: RFD 120 is concrete, direct, and easy to follow on the first pass.
Opening Design with a TOML snippet and terminal mockup makes the user-facing
behavior immediately clear, and the interaction table cleanly untangles
`display` from `window.rows`.
Drawbacks and Risks are unusually honest, citing real manual-test findings on
resize reflow and flicker.
The main drag on prose quality is the Rendering Path section, which lists seven
internal changes packed with private method names instead of staying at the
architectural level.
It also opens Summary with "This RFD adds", uses bolded topic-sentence
paragraphs in Alternatives, and splices clauses with colons.

Positives:

1. Opens Design with TOML config and terminal mockup.
2. Contrasts `display` and `window` modes in a clear table.
3. Grounds drawbacks and risks in real manual testing.

Negatives:

1. Opens Summary with meta-framing ("This RFD adds").
2. Lists private renderer methods instead of staying architectural.
3. Uses bolded topic-sentence paragraphs and frequent colon splicing.

-----

- **From**: jp
- **Date**: 2026-12-17T21:40:01Z

RFD 121: Changelog Fragments and Validation

Rating: 4

Summary: RFD 121 explains a multi-part workflow clearly and grounds every rule
in concrete examples.
The Motivation contrasts developer commit subjects against user-facing release
notes using a real commit from JP, and the Design shows realistic YAML
frontmatter, breaking-change guides, and directory trees.
Alternatives are genuinely evaluated with prior art from VRL and Bevy.
Prose slips in a few places: Summary opens with "This RFD defines", Motivation
uses mid-sentence `therefore`, and the CI Validation section sinks into
low-level GitHub Actions event names and `grep` mechanics while frequently
splicing independent clauses with colons.

Positives:

1. Shows concrete Markdown examples for fragments and breaking changes.
2. Grounds alternatives in prior art from VRL and Bevy.
3. Separates developer commits from user impact with clear tables.

Negatives:

1. Opens Summary with meta-framing ("This RFD defines").
2. Splices independent clauses with colons throughout CI validation.
3. Details low-level GitHub Actions triggers instead of architectural
   boundaries.

-----

- **From**: jp
- **Date**: 2026-12-17T21:40:01Z

RFD 122: Release Pipeline

Rating: 4

Summary: RFD 122 covers a large release workflow without losing clarity or
padding with filler.
Compact tables lay out branches, commands, forge credit patterns, and CI
triggers, and the rendered release notes, upgrade guide, and JSON model examples
make the output concrete.
The Alternatives section is thorough and compares fourteen real trade-offs.
On the downside, Summary opens with "This RFD extends", Motivation leads with an
abstract goal rather than a concrete problem, and the document runs long with
heavy use of inanimate possessives ("the release's directory", "the cut's change
request"), a mid-sentence `therefore`, and semicolon or colon splices.

Positives:

1. Shows realistic rendered release notes, upgrade guides, and JSON.
2. Uses compact tables for layout, commands, forges, and CI.
3. Evaluates fourteen alternatives with concrete trade-offs for each.

Negatives:

1. Opens Summary with meta-framing ("This RFD extends").
2. Opens Motivation with an abstract goal, not a problem.
3. Overuses inanimate possessives and splices independent clauses with
   semicolons.

-----

- **From**: jp
- **Date**: 2026-12-17T21:40:01Z

RFD 123: Distributing the jp Binary

Rating: 5

Summary: RFD 123 is crisp, well-paced, and focused on user-visible behavior from
the first line.
Summary leads directly with what pushing a tag publishes, and Motivation opens
with the concrete cost of `cargo install --git`.
Design presents the asset table, copy-pasteable install commands, and
`dist-workspace.toml` cleanly without drifting into implementation trivia, and
the package-rename and toolchain sections anticipate real migration friction.
Drawbacks, Alternatives, Non-Goals, and Risks are all direct and honest.
Only minor polish items remain: frequent inanimate possessives (`dist`'s,
`justfile`'s), one mid-sentence `therefore`, and a handful of semicolon and
colon splices.

Positives:

1. Leads Summary with behavior and Motivation with concrete friction.
2. Presents assets, install commands, and config clearly up front.
3. Stays architectural and honest about migration and signing limits.

Negatives:

1. Overuses inanimate possessives like "`dist`'s" and "justfile's".
2. Uses one mid-sentence `therefore` in the Release Notes section.
3. Splices a few independent clauses with semicolons and colons.

-----

- **From**: jp
- **Date**: 2026-12-17T21:40:02Z

RFD 124: Source-Mapped Markdown Rendering

Rating: 5

Summary: RFD 124 is one of the tightest, clearest design documents in the set.
Motivation lays out exact failure modes with concrete examples and explains why
neither VitePress nor `jp-serve-web` solves them.
Design opens with a minimal Rust call, a one-line Markdown input, its HTML
output, and a three-row span table, then backs its claims with corpus
measurements across 403 repository files.
Alternatives uses clean subheadings rather than bolded topic-sentence
paragraphs, and there is no filler or hedging anywhere.
The only small blemishes are the "This RFD adds" Summary opener, a few colon
splices, and occasional inanimate possessives.

Positives:

1. Opens Design with minimal input, output, and span table.
2. Backs design claims with measurements across 403 repository files.
3. Uses clean subheadings in Alternatives with zero filler prose.

Negatives:

1. Opens Summary with meta-framing ("This RFD adds").
2. Splices a few independent clauses with colons and semicolons.
3. Uses occasional inanimate possessives like "an alert's title".

-----

- **From**: jp
- **Date**: 2026-12-17T21:40:02Z

RFD 125: Configured Model Details per Provider

Rating: 4

Summary: RFD 125 is direct, well-scoped, and grounded in concrete operational
problems.
Summary leads with the configuration surface instead of meta-framing, and
Motivation cites exact vLLM endpoints and Cerebras log messages.
Design opens with realistic TOML examples and a clean field table, keeps
Provider Overlay at the architectural level, and documents the `--cfg KEY=VALUE`
dotted-key limitation with a working JSON alternative.
Prose quality dips in Alternatives, where all four entries use bolded
topic-sentence paragraphs, and in a few spots that use mid-sentence `therefore`,
inanimate possessives, and dense inline test checklists in the Implementation
Plan.

Positives:

1. Leads Summary with behavior and Motivation with exact errors.
2. Opens Design with realistic TOML examples and field table.
3. Documents the dotted-key CLI limitation with a working workaround.

Negatives:

1. Uses bolded topic-sentence paragraphs for every entry in Alternatives.
2. Uses a mid-sentence `therefore` in Precedence and Request Behavior.
3. Packs detailed unit-test cases into the Implementation Plan.

-----

- **From**: jp
- **Date**: 2026-12-17T21:42:36Z

RFD 140: Browser Frontend for the Review Engine

Rating: 4

Summary: RFD 140 reads cleanly on the first pass, with plain engineering prose,
concrete CLI snippets, and helpful ASCII mockups for narrow and wide layouts.
It avoids AI phrasing tells and forbidden words, and its Motivation grounds the
proposal in specific terminal friction points.
Its main prose weakness is altitude: the Design section drifts into UI
implementation details such as pixel offsets, DOM reparenting, and polling
intervals, stretching the document to nearly 600 lines.
Several dense bullet lists and frequent inanimate possessives ("a comment's
highlighted passage", "the tab's sessionStorage") also slow scanning.

Positives:

1. Opens with concrete terminal friction and clear user workflows.
2. ASCII mockups show phone and desktop layouts clearly.
3. Plain, direct prose free of AI phrasing tells.

Negatives:

1. Design section prescribes low-level DOM and pixel details.
2. Document exceeds 590 lines with dense multi-sentence bullets.
3. Uses inanimate possessives frequently throughout the design text.

-----

- **From**: jp
- **Date**: 2026-12-17T21:42:36Z

RFD 141: Conversations Resolve from Their Stored Config

Rating: 4

Summary: RFD 141 is a tight, well-structured Decision RFD that explains a subtle
config resolution bug without fluff.
The Context section contrasts the intended rule against current behavior using a
clear comparison table, and the Decision and Consequences sections stay direct,
honest, and easy to scan.
There are no AI tells or hedging phrases.
Two habits hold it back from a top score: frequent inanimate possessives ("the
invocation's directives", "each field's value type") and internal Rust function
and test names embedded directly in body paragraphs instead of staying in
References.

Positives:

1. Context table clearly maps value types to resolution behavior.
2. Consequences section honestly weighs simpler rules against regressions.
3. Concise, direct prose with no hedging or filler.

Negatives:

1. Embeds internal Rust function and test names in prose.
2. Uses inanimate possessives repeatedly across every section.
3. Includes a colon splice inside the Context table.

-----

- **From**: jp
- **Date**: 2026-12-17T21:42:36Z

RFD 142: Scoped Config Sources

Rating: 4

Summary: RFD 142 presents a complex CLI grammar clearly, opening the Design
section with annotated `jp query` examples and compact lookup tables for syntax,
parsing, and strategies.
Motivation, Drawbacks, and Alternatives are concrete and well reasoned.
The prose is generally direct and readable, though a few style-guide slips
appear repeatedly: mid-sentence `therefore` appears twice, inanimate possessives
appear throughout ("the workspace's label rules", "the partial's serialized JSON
representation"), and several paragraphs name internal Rust functions or
reference a bare ticket ID.
A few "today" references also add unnecessary temporal framing.

Positives:

1. Annotated CLI examples introduce the syntax right away.
2. Grammar and strategy tables make edge cases scannable.
3. Explains strategy defaults through concrete failure modes.

Negatives:

1. Uses mid-sentence `therefore` twice in the Design section.
2. Repeats inanimate possessives across prose and examples.
3. Names internal Rust symbols and a bare ticket ID.

-----

- **From**: jp
- **Date**: 2026-12-17T21:42:36Z

RFD 143: Content Blocks in the Conversation Stream

Rating: 2

Summary: RFD 143 has a solid technical structure with clear JSON examples,
comparison tables, and a well-ordered implementation plan, but its prose style
fights the reader.
It opens Summary with "This RFD changes..." meta-framing and relies heavily on
compressed riddle prose, omitted relative pronouns ("the payloads its rules
select", "content its reader does not receive"), and vague actor stand-ins ("a
new build", "an older build") instead of naming versions of `jp`.
Bolded topic-sentence paragraphs, frequent colon splices between independent
clauses, and repeated "today" temporal framing further reduce readability.

Positives:

1. Concrete JSON and placeholder examples clarify stored formats.
2. Comparison tables map content blocks to provider behavior.
3. Implementation plan sequences cross-RFD dependencies clearly.

Negatives:

1. Heavy compressed riddle prose and garden-path contact clauses.
2. Uses vague "a build" stand-ins instead of `jp`.
3. Uses bolded topic-sentence paragraphs and "This RFD" meta-framing.

-----

- **From**: jp
- **Date**: 2026-12-17T21:42:36Z

RFD 144: Stored Conversation Format Compatibility

Rating: 5

Summary: RFD 144 is a model Decision RFD under the current style guide.
It leads with the compatibility rules directly in present tense, names concrete
actors ("different versions of `jp`", "older versions of JP") instead of vague
stand-ins, and avoids inanimate possessives, colon splicing, and AI tells.
The Context table pinpoints the exact data-loss hazard in four rows, and the
seven numbered rules are crisp, unambiguous, and supported by a concrete JSON
example and error message.
Minor improvements could fold the inline version-number rationale into an
Alternatives section and trim slight repetition of the load-drop-save rule.

Positives:

1. Direct, plain prose that reads cleanly on first pass.
2. Names concrete actors and avoids inanimate possessives throughout.
3. Numbered rules and tables make the policy unambiguous.

Negatives:

1. Omits a dedicated Alternatives section for version numbers.
2. Repeats the load-drop-save explanation across several sections.
3. Rule 6 leans slightly on transitional rollout framing.

-----

- **From**: jp
- **Date**: 2026-12-17T21:42:36Z

RFD 145: Built-in add_attachment Tool

Rating: 2

Summary: RFD 145 grounds its motivation in real tools and shows user-facing
TOML, JSON, and terminal output early, with thorough Drawbacks and Alternatives.
However, the prose suffers from dense compressed phrasing and stacked contact
clauses ("attaches files its access grants allow", "the error any tool returns
for a denied path", "a declaration that a recorded resource names").
It opens Summary with "This RFD adds...", uses colon splicing between
independent clauses throughout, includes bolded topic-sentence lead-ins, uses
mid-sentence `therefore`, and leaves a stray `<!-- end list -->` HTML comment in
the Design section.

Positives:

1. Grounds motivation in concrete screenshot tool workflows.
2. Shows user-facing TOML, JSON, and terminal output first.
3. Thorough Drawbacks and Alternatives sections cover real tradeoffs.

Negatives:

1. Dense contact clauses and riddle prose slow reading.
2. Frequent colon splices between independent clauses throughout Design.
3. Leaves a stray HTML comment and bolded lead-ins.

-----

- **From**: jp
- **Date**: 2026-12-17T21:46:38Z

RFD 148: Images in Tool Call Responses

Rating: 4

Summary: RFD 148 is well structured, concrete, and free of AI buzzwords.
It opens Motivation with a real browser-automation workflow and opens Design
with terminal output, JSON examples, and provider limit tables that make the
behavior easy to follow.
The main drag on readability is sentence-level friction.
Several sections open with "This RFD..." meta-framing instead of stating the
behavior directly.
Independent clauses are frequently spliced with colons or semicolons, inanimate
`'s` possessives appear throughout, and a few stacked contact clauses ("A file
that a directory or a glob pattern matched") force a second read.

Positives:

1. Motivation opens with a concrete browser-automation problem.
2. Design leads with terminal output and clear JSON examples.
3. Provider tables make complex limits easy to scan.

Negatives:

1. Multiple sections use "This RFD" meta-framing instead of behavior.
2. Independent clauses are frequently spliced with colons and semicolons.
3. Stacked contact clauses and inanimate possessives slow down reading.

-----

- **From**: jp
- **Date**: 2026-12-17T21:46:38Z

RFD 149: Shared Content Model

Rating: 4

Summary: RFD 149 keeps its scope tight and stays at an architectural level
without implementation bloat.
The superset rule is stated clearly up front, and compact tables map MCP types,
content placement, and crate dependencies cleanly.
Prose quality slips in a few recurring ways.
The summary and compatibility sections fall back on "This RFD..." meta-framing,
and several paragraphs lean on "today" temporal framing instead of describing
the design directly.
Colon and semicolon splicing between independent clauses, frequent inanimate
`'s` possessives, and occasional clipped phrasing ("what the rule above says to
carry") add avoidable friction.

Positives:

1. Compact tables map MCP types and crate boundaries clearly.
2. Design stays architectural without leaking low-level implementation details.
3. Alternatives explain rejected designs concisely with concrete reasons.

Negatives:

1. Summary and compatibility sections rely on "This RFD" meta-framing.
2. Repeated "today" references frame the design against current state.
3. Colon splicing and clipped phrasing occasionally obscure the meaning.

-----

- **From**: jp
- **Date**: 2026-12-17T21:46:38Z

RFD 150: Delegated Review

Rating: 3

Summary: RFD 150 has strong structure and thorough examples.
It leads the summary with behavior, defines domain terms up front, and grounds
the design in concrete CLI sessions, JSON payloads, prompt excerpts, TOML
config, and a clear surfaces table.
The prose itself is much harder to read than the structure suggests.
Compressed phrasing, pronoun riddles ("While one waits", "Starting one"), and
stacked contact clauses regularly force rereading to find the subject or verb.
Pervasive inanimate `'s` possessives and frequent colon splicing between
independent clauses compound the density across almost every section.

Positives:

1. Summary leads with behavior and defines terminology up front.
2. Concrete CLI, JSON, prompt, and TOML examples ground design.
3. Surfaces table maps every operation across all three interfaces.

Negatives:

1. Compressed riddle prose and pronoun riddles force frequent rereading.
2. Stacked contact clauses create garden-path sentences throughout the design.
3. Inanimate possessives and colon splicing saturate nearly every section.

-----

- **From**: jp
- **Date**: 2026-12-17T21:46:38Z

RFD 151: Config Merging Is Associative

Rating: 5

Summary: RFD 151 is a crisp, focused decision document that reads cleanly on the
first pass.
It states the associativity rule in the opening sentence without meta-framing,
then demonstrates the problem with a six-row table of concrete merge failures
across every mergeable type.
The decision and consequences are concise, specific, and free of AI tells or
compressed riddles.
Only minor style friction remains: a few spec-speak phrases ("satisfy this law",
"bring all mergeable types into compliance"), a couple of inanimate `'s`
possessives, and one colon splice between independent clauses.

Positives:

1. Opening sentence states the decision directly without meta-framing.
2. Concrete failure table proves the bug across every type.
3. Sentences stay short, direct, and easy to parse immediately.

Negatives:

1. Uses mild spec-speak like "satisfy this law" and "compliance".
2. One colon splices two independent clauses in the decision.
3. A few inanimate possessives could be plain compound nouns.

-----

- **From**: jp
- **Date**: 2026-12-17T21:46:38Z

RFD 153: Production Code Does Not Panic

Rating: 5

Summary: RFD 153 is clear, direct engineering prose from top to bottom.
It opens with the rule rather than meta-framing, grounds the context in concrete
main-thread and worker-thread failure modes, and synthesizes five real-world
Rust references without filler.
The four-step decision hierarchy, concrete `never!` example, and honest
consequences section make the policy easy to apply and scan.
There are no AI buzzwords, pronoun riddles, or garden-path sentences.
Minor nits are limited to a handful of colon splices between independent
clauses, a few inanimate `'s` possessives, and occasional passive phrasing in
the enforcement section.

Positives:

1. Context grounds panics in concrete user-visible failure modes.
2. Priority-ordered rules and code example make the policy actionable.
3. Prose reads plainly with varied cadence and zero filler.

Negatives:

1. Several independent clauses are spliced with colons.
2. A few inanimate possessives appear across context and recovery.
3. Enforcement and marker sections lean occasionally on passive voice.
