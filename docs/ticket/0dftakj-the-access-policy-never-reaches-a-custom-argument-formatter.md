# The access policy never reaches a custom argument formatter

- **Status**: Done
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-09-04
- **Implements**: 076
- **Label**: package=jp_cli
- **Label**: package=jp_tool
- **Label**: type=bug

A local tool with `style.parameters = "<command>"` runs that command with a
`Context` whose `access` field is absent, so it deserializes as `None` —
indistinguishable from "this tool has no access grants".

`format_args_custom` builds the context JSON by hand
(`crates/jp_cli/src/render/tool.rs:812-823`) with `action`, `root`,
`workspace_id`, and `conversation_id`, and nothing else.
The `Run` path does plumb the compiled policy (`execute_local` takes `access:
Option<&jp_tool::AccessPolicy>`, `crates/jp_llm/src/tool.rs:832`), so the same
tool binary sees its grants for one action and not the other.

RFD 076 Phase 3 covers both halves and only one shipped:

> Include access policy in the JSON context passed to tool commands in
> `execute_local()` and the `FormatArguments` path.

## What this is not

Enforcement is cooperative.
`run_tool_command` never clears the environment
(`crates/jp_llm/src/tool.rs:461`), so a local tool binary can read any variable
with `std::env::var` on either path, policy or no policy.
Passing the policy to the formatter does not create a boundary that isn't there
on the `Run` path.

The defect is narrower and worth fixing on its own terms: a tool author who
*wants* their formatter to honour the grants it was given has no way to read
them.
A formatter that renders a preview of what a call will touch cannot say "this
variable is denied" without them.

## Scope

- Compile the policy once and pass it into both context constructions, rather
  than compiling it twice with two chances to diverge.
- A test covering both `Action::Run` and `Action::FormatArguments` on one tool
  with one policy, asserting the `access` field is present and equal in both.

Predates `access.env`: `access.fs` has had the same gap since `ab94ec0a` (#727).

## Comments

-----

- **From**: jp
- **Date**: 2026-09-18T17:18:24Z

Fixed.
A custom argument formatter now receives `context.access`, compiled from the
same `access` config and approval store the `Run` path uses.

`Option<&jp_tool::AccessPolicy>` threads through `ToolRenderer::render_approved`
into `format_args_custom`, which adds the field next to `action`, `root`,
`workspace_id`, and `conversation_id`.
`ToolCoordinator` gained the workspace root and the approval store through a
`with_access(root, approvals)` builder rather than two more parameters on
`ToolCoordinator::new` — that constructor has 78 call sites, 77 of them in
tests, and the churn would have buried the fix.
A coordinator built without it sends a null `access`, which is what every test
coordinator and every non-formatter path does today.

The policy is compiled only for `ParametersStyle::Custom`.
Not an optimization: `compile_tool_policy` returns `Err` for a malformed rule,
and the render path's only way to report one is `RenderOutcome::Suppressed`,
which aborts the call.
Compiling for the built-in styles would let a bad `access` block suppress a tool
call that never reaches a formatter.

## On "compile the policy once"

The scope section asks for one compilation passed into both context
constructions.
Taken literally that means caching a policy across the permission prompt and the
run — and the approval store can be written between them (trust-on-first-use),
so the cache would serve a stale approval.
What the bullet was protecting is the divergence risk, and that is gone: both
sites call `compile_tool_policy` with the same three inputs, so there is one
rule rather than two.
The hand-built JSON object that was the actual source of the drift no longer
exists.

## Tests

Two, one per layer, each watched fail on its own:

- `test_format_args_custom_exposes_access_policy` (`render/tool_tests.rs`) —
  the renderer contract, following
  `test_format_args_custom_exposes_invocation_ids` beside it.
  A formatter of `echo {{context.access.env[0].name}}=...`, asserted exactly as
  `AWS_*=true`.
  Field by field rather than a JSON blob, since the blob's key order is not part
  of the contract.
- `custom_formatter_receives_the_tools_access_grants`
  (`cmd/query/tool/coordinator_tests.rs`) — the wiring, through
  `render_approved_tool` on a `local` tool declaring an `access.env` rule.

With the renderer half restored and only the coordinator half neutered, the
first passed and the second still failed, which is what establishes that the
second tests the compile-and-pass wiring rather than re-testing the renderer.

Both use `env` rules: `compile_env` needs no canonicalization and no approval
lookup, so the tests pin the plumbing without dragging in the approval lifecycle
that `access/compile_tests.rs` already covers.

Enforcement stays cooperative, as the description says — `run_tool_command`
still never clears the environment.
This makes the grants readable by a formatter that wants to honour them; it
creates no boundary.
