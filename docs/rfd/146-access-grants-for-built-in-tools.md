# RFD 146: Access Grants for Built-in Tools

- **Status**: Discussion
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-11-25
- **Extends**: [RFD 076]
- **Required by**: [RFD 145]
- **Summary**: Gives built-in tools the access policy local tools receive,
  checked with the same functions and configured the same way.

## Summary

This RFD makes built-in tools follow the access grants of [RFD 076].
A built-in tool receives the context a local tool receives, the workspace root
and its compiled access policy, and checks it with the same functions.
Configuration accepts an `access` block on a built-in tool, and the `'*'` block
applies to built-in tools as it does to local ones.

## Motivation

[RFD 076] gives a tool an access policy, such as which paths it may read or
change and which environment variables it may see.
It applies the policy to local tools and command plugin tools, and leaves
built-in tools out:

- An `access` block on a named built-in tool is a configuration error.
- The `'*'` block passes over built-in tools.
- "Host-side enforcement for builtin or MCP tools is left to a follow-up RFD."

That was free while no built-in tool touched anything a policy covers.
`describe_tools`, the one built-in tool JP has, reads no files.

A built-in tool that reads files changes this.
[RFD 145] adds one, `add_attachment`.
Without this RFD such a tool has two options, and both are wrong:

- **No policy.** A user who restricts every tool to `src/` through the `'*'`
  block has one tool that reads the whole workspace, and no setting to change
  that.
- **A check of its own.** The tool gets its own rule syntax, its own path
  matching, and its own answers for symlinks and `..`, beside the ones [RFD 076]
  defines.

A user should not have to know whether a tool is built in to know which rules it
follows.

## Design

### What the user sees

An `access` block works on a built-in tool:

```toml
[[conversation.tools.add_attachment.access.fs]]
path = "tmp/screenshots"
read = true
```

The rules mean what [RFD 076] says they mean for any tool:

| Configuration                      | A built-in tool gets                         |
| ---------------------------------- | -------------------------------------------- |
| Its own `access` block             | That block, whole                            |
| No block of its own, a `'*'` block | The `'*'` block                              |
| Neither                            | No policy: unrestricted inside the workspace |

A built-in tool that is denied returns an error that says what was denied, what
is granted, and where the grants are set (see [What a built-in tool owes the
user](#what-a-built-in-tool-owes-the-user)).

### Built-in tools receive the tool context

A local tool receives `jp_tool::Context` on its standard input: the workspace
root, the action, the compiled access policy, and the workspace and conversation
IDs.
A built-in tool receives the same value as an argument:

```rust
// jp_mcp::server::builtin
#[async_trait]
pub trait BuiltinTool: Send + Sync {
    async fn execute(
        &self,
        ctx: &Context,
        arguments: &Value,
        answers: &IndexMap<String, Value>,
    ) -> Outcome;
}
```

The JP MCP Server already holds everything in it.
An `Execution` carries the root, the compiled policy, and the invocation's IDs
for every tool, and passes them on for a local command and a command plugin.
For a built-in tool it passes them into `execute`.

The MCP Host compiles the policy, as it does for every tool.
A policy that fails to compile is delivered as a tool error and the tool does
not run.

### One check

A built-in tool checks access with the functions local tools use, on the same
`Context`: `check_read`, `check_create`, `check_update`, `check_delete`, and
`check_execute`.
Nothing about the evaluation is specific to built-in tools:

- Paths are workspace-relative and resolved by the check, following symlinks.
- The longest matching rule wins, and a rule without the capability denies.
- A path that leaves the workspace is rejected, with or without a policy.
- Without a policy, everything inside the workspace is granted.

A built-in tool checks every path it is about to touch, not only the path it was
given.
A tool that reads through another component hands that component only paths it
has checked.
If the component expands a path on its own and reads what it finds in the same
step, as the file attachment handler does for a directory or a glob, the tool
does not hand it such a path.

A built-in tool checks the resource types that have checks.
Today that is the filesystem.

### What a built-in tool owes the user

A built-in tool's access is the user's configuration, not the tool's.
The `BuiltinTool` trait documents this as its contract, because the author of
the next built-in tool reads the trait and not this RFD:

1. **Assume no access.** The policy can be narrower than anything the tool was
   written with in mind, including a `'*'` block the user wrote for other tools.
   A tool does not count on the whole workspace, or on the directory it usually
   works in.
2. **Check before touching.** Every path, with the capability the operation
   needs, before the read or the write.
3. **A denial is an error.** The tool returns a failed result, never an empty or
   partial success that reads as "nothing there".
4. **The error says how to fix it.** It names the capability and the path that
   were denied and the paths the policy does grant, and says where grants are
   set: the tool's own `access` block, or the `'*'` block it inherits when it
   has none.

One function in `jp_mcp::server::builtin` turns a failed check into that error,
so every built-in tool words it the same way:

```txt
`add_attachment` may not read tmp/screenshots/home.png.
Its access grants allow reading: src.
Grants are set in the tool's `access` block under `conversation.tools`, or
inherited from `conversation.tools.'*'.access` when the tool has none.
```

The failed check already carries the capability, the path, and the granting
paths (`FsAccessError::Denied`).

Each built-in tool that touches a resource has a test that calls it with a
denied path and expects this error.

### Who enforces

[RFD 076] calls its model cooperative: JP hands a tool the policy, and the tool
checks itself.
For a local tool the two are different parties, which is why [RFD 075] adds an
OS sandbox around the subprocess.

For a built-in tool they are the same party.
The tool is JP's own code, compiled into the `jp` binary and reviewed in this
repository, so the check inside it is JP enforcing the policy.

|                    | Local tool                           | Built-in tool                    |
| ------------------ | ------------------------------------ | -------------------------------- |
| Policy source      | [RFD 076] configuration          | [RFD 076] configuration      |
| Check              | `Context` functions, in the tool     | `Context` functions, in the tool |
| Who wrote the tool | Anyone                               | JP                               |
| OS sandbox         | [RFD 075], around the subprocess | None                             |

The OS sandbox of [RFD 075] does not apply to a built-in tool.
It confines a subprocess, and a built-in tool runs inside the `jp` process,
which has to keep its own access to conversation storage, configuration, and
providers.

### Configuration

Two rules of [RFD 076] change, for built-in tools only:

| Rule in [RFD 076]                             | With this RFD      |
| ------------------------------------------------- | ------------------ |
| `access` on a named built-in tool is an error     | It is accepted     |
| The `'*'` access block passes over built-in tools | It applies to them |

Both stay as they are for MCP tools.

The second row reverses a decision [RFD 076] made on purpose.
Its `'*'` block passes over built-in tools because they could not consume a
policy: applying it would have promised a restriction nothing enforced.
With this RFD a built-in tool consumes the policy, so that reason is gone, and
passing over would leave the opposite gap: a workspace that confines every tool
to `src/` through the `'*'` block would still have one tool that reads the whole
workspace.

Whole-block replacement is unchanged: a built-in tool that declares any rule of
its own uses its own block and ignores the `'*'` block.

### Compatibility

- **No configuration becomes invalid.** A block that was rejected is accepted.
- **Existing `'*'` blocks reach built-in tools.** `describe_tools` touches
  nothing a policy covers, so no existing setup behaves differently.
  A built-in tool added later is restricted by a `'*'` block from its first
  release, as a local tool is.
- **Every `BuiltinTool` implementation changes.** The trait is internal to this
  repository.

## Drawbacks

- **Nothing forces a built-in tool to check.** A built-in tool that forgets the
  check ignores the policy, and no sandbox catches it.
  What stands in for the sandbox is review and a test for each built-in tool
  that touches a resource.
- **A `'*'` block written for local tools restricts built-in tools too.** A
  workspace that limits every tool to `src/` leaves `add_attachment` unable to
  read `tmp/screenshots`, though nobody configured that tool.
  The failure is visible: the first call returns an error that says where the
  grants come from, and one `access` block on the tool fixes it.
- **The context holds more than a built-in tool needs.** `action` is always
  `run` for a built-in tool.

## Alternatives

### Keep the `'*'` block passing over built-in tools

[RFD 076] decided this, and a built-in tool would then follow only a block
declared on it.
A `'*'` block written for local tools could never break a built-in tool.

Rejected because of which mistake each choice leaves room for:

| The `'*'` block            | What goes wrong                                  | How it shows               |
| -------------------------- | ------------------------------------------------ | -------------------------- |
| Applies to built-in tools  | A built-in tool is restricted further than meant | An error on its first call |
| Passes over built-in tools | A built-in tool is not restricted at all         | It does not                |

The choice reverses if built-in tools appear whose access a user cannot
reasonably be expected to configure.
Those need defaults of their own, not an exemption.

### Check in the MCP Host, before the tool runs

The Host could check a tool's path arguments against the policy and call the
tool only when they pass.
Rejected because the Host does not know what an argument resolves to: a
directory, a glob, or a URI that a handler expands into several files.
[RFD 076] has tools check themselves for the same reason: only the tool knows
which paths it touches and with which capability.

### Ship file-reading tools as local tools

A local tool gets the policy and the OS sandbox with no change to built-in
tools.
Rejected because it decides how a tool is built by how it is confined.
A built-in tool can call JP's attachment handlers in process and return
resources and images without a serialized format; a local tool waits on the
output format of [RFD 058].

### A check inside each built-in tool, with its own rules

Rejected: it is the second option in the Motivation.

### Deny by default for built-in tools

A built-in tool without rules could be denied everything, which is safer than
unrestricted access inside the workspace.
Rejected because it makes built-in tools the exception: the same configuration
would mean one thing for a local tool and another for a built-in one.

### Check at load that a built-in tool can still work

A built-in tool could declare the capabilities it needs, and JP could warn when
an enabled tool's policy grants none of them.
Deferred: with one built-in tool that reads files, the error on its first call
says the same thing.

## Non-Goals

- **MCP tools.** A tool on an upstream MCP server runs outside JP, and JP cannot
  check what it touches.
  `access` on an MCP tool stays an error.
- **An OS sandbox for built-in tools.**
- **New resource types or new checks.** This RFD decides which tools follow the
  policy, not what the policy can express.
- **Config access for built-in tools.** [RFD 078] defers `access.config` for
  built-in tools because they receive no context.
  This RFD supplies the context; what a built-in tool may do to configuration is
  still that RFD's follow-up.
- **A filesystem handle that checks for the tool**, so that a tool cannot reach
  a file without the check.

## Risks and Open Questions

- **Two RFDs change `BuiltinTool::execute`.** [RFD 142] changes what it returns
  and this RFD changes what it receives.
  They can land in either order.
- **Paths reached through another component.** `add_attachment` reads files
  through an attachment handler, and the file handler expands a directory or a
  glob and reads the files in one step.
  [RFD 145] therefore takes one file per call.
  A built-in tool that wants more needs a component that lists paths before it
  reads them.
- **Only the filesystem is checked today.** A built-in tool that fetches a URL
  is not restricted by `access.net` until network rules have a check.

## Implementation Plan

### Phase 1: Context for built-in tools

Add the context parameter to `BuiltinTool::execute`, and build it in the JP MCP
Server from the execution's root, policy, and invocation.
Document the contract on the trait, and add the function that words a denial.
No behavior changes: no built-in tool reads the context yet.

This phase can be merged independently.

### Phase 2: Configuration

Accept `access` on a named built-in tool, and apply the `'*'` access block to
built-in tools.
Narrow the post-merge validation, and the documentation of `access` in
`jp_config`, to MCP tools.

Depends on Phase 1.

## References

- [RFD 058]: The tool output format for local tools.
- [RFD 075]: The OS sandbox for tool subprocesses.
- [RFD 076]: Tool access grants.
- [RFD 078]: Tool config mutation.
- [RFD 142]: The content types, and what built-in tools return.
- [RFD 145]: The `add_attachment` tool, the first built-in tool that reads
  files.

[RFD 058]: 058-typed-content-blocks-for-tool-responses.md
[RFD 075]: 075-tool-sandbox-and-access-policy.md
[RFD 076]: 076-tool-access-grants.md
[RFD 078]: 078-tool-config-mutation.md
[RFD 142]: 142-shared-content-model.md
[RFD 145]: 145-built-in-add_attachment-tool.md
