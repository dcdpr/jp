# RFD 145: Built-in add_attachment Tool

- **Status**: Discussion
- **Category**: Design
- **Authors**: Jean Mertz <git@jeanmertz.com>
- **Date**: 2026-11-24
- **Requires**: [RFD 141], [RFD 065], [RFD 146]
- **Summary**: Adds a built-in `add_attachment` tool with which the assistant
  attaches files its access grants allow, as `--attach` does.

## Summary

This RFD adds a built-in `add_attachment` tool.
It gives the assistant what `--attach` gives the user: the assistant names a
file, JP checks it against the tool's access grants, and the file becomes an
attachment of the conversation.
The tool returns the file as a resource, so the assistant sees it in the same
turn, as text or as an image.

## Motivation

Only the user can attach something to a conversation, with `--attach` or
`conversation.attachments`.

Some tools write their result to a file and report where it is:

- Safari's MCP server has a `screenshot` tool.
  As this project uses it, the caller names a path and the tool saves the PNG
  there.
- The workspace's `debug_app_screenshot` tool writes a PNG and returns its path.
  Its summary says: "The image reaches the assistant only when a human attaches
  the file on a following turn."

[RFD 141] delivers the images a tool returns as content.
A path is text, and nothing turns it into content except the user, with `jp
query -a <path>` on the next turn.

In a web development loop the assistant edits a stylesheet, takes a screenshot,
and needs to look at it.
Today every look costs the user a turn.

The workspace's file tools do not close the gap.
`fs_read_file` is a local tool, and a local tool returns text until [RFD 058]
gives it a format that can carry an image.

## Design

### What the user sees

The user enables the tool and says where the assistant may attach files from:

```toml
[conversation.tools.add_attachment]
enable = true
run = "unattended"

[[conversation.tools.add_attachment.access.fs]]
path = "tmp/screenshots"
read = true
```

The assistant attaches the file it told the screenshot tool to save:

```json
{
  "name": "add_attachment",
  "arguments": {
    "uri": "tmp/screenshots/home.png"
  }
}
```

The terminal shows the call and one line for the result, and the assistant sees
the image:

```txt
[image: image/png, 2880x1800, 1.2 MB]
```

The user attaches nothing and spends no turn.

The file is now an attachment of the conversation, as if the user had passed it
to `--attach`.
`jp attachment ls` and `jp conversation show` list it, `jp attachment rm`
removes it, and a fork carries it.

A file the grants do not allow is refused with the error any tool returns for a
denied path, which names the capability and the paths that are granted.

### The tool

`add_attachment` is a built-in tool with one parameter:

| Parameter | Type   | Meaning                                                 |
| --------- | ------ | ------------------------------------------------------- |
| `uri`     | string | A path to one file, or the URI of a declared attachment |

A value without a scheme is a path, read as a `file` URI relative to the
workspace root.

JP resolves the URI the way it resolves an attachment the user adds: it finds
the handler registered for the scheme, hands it the one URI, and reads the
resources the handler returns.

### What attaching means

Attaching has the two parts it has for `--attach` under [RFD 065]:

1. **A resource enters the conversation.** The tool returns the resolved content
   as `resource` blocks in its tool call response.
2. **The attachment is declared.** The URI is added to
   `conversation.attachments` with a `ConfigDelta`.

A resource is a content block, and a block sits in the message that brought it
into the conversation ([RFD 142]): the user message when the user attaches, the
tool call response when a tool returns it.
`add_attachment` is a tool that returns a resource, so nothing that happens to
the resource is specific to this tool:

| What happens to the resource                  | Defined by                           |
| --------------------------------------------- | ------------------------------------ |
| It is recorded                                | [RFD 143]                        |
| It is delivered to the provider               | The content mapping of [RFD 143] |
| An image is checked and delivered as an image | [RFD 141]                        |
| Its text is bounded                           | [RFD 115]                        |
| It is a snapshot, and is not resolved again   | [RFD 065]                        |

What the tool adds is the declaration, which makes the file an attachment and
not only tool output:

- `jp attachment ls` and `jp conversation show` list it.
- `jp attachment rm` removes the declaration.
- A fork carries it.

The MCP Host records both parts in one write.
When it records the response to an `add_attachment` call, it writes the
declaration's URL on the resource ([RFD 065]) and appends the `ConfigDelta` that
adds the declaration to `conversation.attachments`.

The Host declares only what it recorded.
A response that no longer holds the resource declares nothing:

- A result edited by the user is recorded as text, without the resource ([RFD
  143]).
- A denied, skipped, or rejected call is recorded as one text block written by
  the Host.

Declaring the file in those cases would make the next query resolve it, and
bring back content the user edited out of the result.

A declaration that a recorded resource names is not resolved on later
invocations ([RFD 065]).
The `ConfigDelta` therefore changes nothing for the turn in progress.

Compaction treats the call as it treats any tool call: a policy that strips or
omits the call removes the resource with the rest of the response.

This depends on [RFD 065].
Before it, JP resolves every declared attachment on every invocation and
prepends the content to the first user message: a declared screenshot would be
delivered twice, and would rewrite the start of every later request.

### Which files the assistant may attach

The tool is off until a workspace enables it.
Once enabled, it follows the access grants of [RFD 076], which [RFD 146] extends
to built-in tools:

| Setting     | Decides                               | When unset                   |
| ----------- | ------------------------------------- | ---------------------------- |
| `access.fs` | The directories files may come from   | What it means for every tool |
| `run`       | Whether each call asks the user first | The tool default             |

The tool needs `read` on a file to attach it, and it checks the file before the
handler reads it.
Nothing about the rules is specific to this tool:

- A rule names a workspace-relative path prefix, and the longest matching prefix
  wins.
- A rule without `read` denies.
- A path that leaves the workspace through `..` or a symlink is rejected.
- The tool uses its own `access` block if it has one, and the `'*'` block
  otherwise.
- With no rules at all, access within the workspace is unrestricted.

<!-- end list -->

```toml
[[conversation.tools.add_attachment.access.fs]]
path = "docs"
read = true

# A narrower rule without `read` denies.
[[conversation.tools.add_attachment.access.fs]]
path = "docs/private"
```

The tool has no rules of its own.
In particular it does not filter by file type: a grant is a directory, and a
directory set aside for the purpose, such as `tmp/screenshots`, limits the tool
to what is written there.

**Other schemes.** A URI that is not a file is accepted only when the
conversation already declares it as an attachment: the user chose to resolve it,
and the assistant is asking for its current content.
The assistant cannot attach a new URL or the output of a new command.

**Limits.** The handler's own limits apply, such as the 10 MiB cap on a binary
file.

### One file per call

A call attaches one file.
The tool checks the path it was given, refuses a directory, and hands the
handler that one file.

It does not accept a directory or a glob pattern.
The file handler expands those and reads each file in the same step
(`Handler::get`), which leaves the tool no point at which to check a file before
it is read, as [RFD 146] requires.
The handler reads `*`, `?`, and `[` in a path as glob syntax, so the tool
refuses a path that contains one.

The assistant attaches several files with several calls.

### Attaching again

An attachment is a snapshot.
The assistant gets the current content of something already attached by
attaching it again: the declaration stays as it is, and a new resource is
recorded in addition to the old one.
`--attach` on a URI that is already attached does the same for the user.

### Compatibility

This RFD stores nothing in a form of its own.
The resource is a block of a tool call response in the forms [RFD 143] defines,
and the declaration is the `ConfigDelta` that `--attach` writes.

## Drawbacks

- **A look costs two tool call cycles.** One call writes the file and the next
  attaches it.
  Both in one cycle would race, because the calls of a cycle can run
  concurrently.
- **One file per call.** Attaching the files of a directory takes a call for
  each.
- **The list of attachments grows.** A loop that saves each screenshot under a
  new name adds a declaration each time.
  Saving over one path adds one.
- **A grant is a whole directory.** The tool can attach any file in a granted
  directory, whatever its type.
  A screenshot tool that writes alongside other files exposes those files to it.
- **Two ways to read a text file.** A workspace that has `fs_read_file` now has
  a second tool that reads files, without line ranges.
- **The assistant has to call it.** A model that does not think to look reads
  only the path, as today.

## Alternatives

### Return the resource without declaring it

The tool could return the file's content and leave `conversation.attachments`
alone.
Rejected because it makes a second kind of attachment: one the user cannot list
or remove, that a fork does not carry, and that differs from what `--attach`
produces for the same file.

### Record the resource in the turn's user message

The resource could be added to the user message that opened the turn, where the
resources the user attached sit.
Rejected because that message is already recorded and was already sent.
Changing it rewrites history, and changes the provider request from the start of
the turn.
A block sits in the message that brought it in ([RFD 142]), and here that is the
tool call response.

### Through tool config mutation

[RFD 078] lets a local tool propose configuration changes behind `access.config`
grants, and `conversation.attachments` is one of its examples.
Not used here because it covers local tools only, and because a grant on that
path lets a tool declare any URI, where this tool's grants name the files it may
attach.
The record is the same either way: a `ConfigDelta`.

### Name it `add_resource` or `read_resource`

`Resource` is the type that holds the content ([RFD 142]).
The word the user types and configures is attachment: `--attach`, `jp
attachment`, `conversation.attachments`.
The tool does what `jp attachment add` does, and is named after it.

### Filter by file extension

The tool could accept only listed extensions, through an option of its own or
through a pattern in an `access.fs` rule, such as `tmp/screenshots/*.png`.

- An option of its own is a second place for rules about what a tool may read.
  [RFD 076] rejects security rules in the untyped `options` map.
- A pattern in `access.fs` is a change to [RFD 076] for every tool.
  Its rule paths are literal, with semantics [RFD 075] can enforce in the OS
  sandbox, and Linux's Landlock grants file hierarchies, not patterns
  ([Landlock]).

Deferred for now.
A dedicated directory does the job, and a filter can be designed for `access.fs`
as a whole when a tool needs one.

### Accept a directory or a glob

`--attach` takes both, and the file handler expands them.
Deferred because the handler expands and reads in one step, so the tool could
only check a file after it was read.
A step in the handler interface that lists the files before reading them makes
this possible, and [RFD 065] is already changing that interface.

### Ship it as a local tool

A local tool follows access grants today and gets the OS sandbox of [RFD 075].
Rejected because a local tool cannot call the attachment handlers in process,
and cannot return an image until [RFD 058].
[RFD 146] gives a built-in tool the same grants.

### Make each tool return the image

Rejected because JP cannot change a third-party MCP server, and a local tool
cannot return an image until [RFD 058].

### Embed the file after the tool runs

A per-tool setting could name the argument that holds the path, and the MCP Host
could read the file and add it to that tool's response.
It saves the second cycle.
Deferred: it needs configuration for each tool, and it resolves the file the
same way, so it can be added on top of this tool if the extra cycle proves
costly.

### Describe the image in text

A tool could send the file to a model with vision and return a description.
The assistant never sees the pixels it is asked to judge.
It works as a stopgap.

## Non-Goals

- **Removing an attachment.** The assistant cannot remove one, and `jp
  attachment rm` is unchanged.
- **Changing how the user attaches.** `--attach` and `conversation.attachments`
  are unchanged.
- **Deciding how long a resource stays in requests.** Compaction owns it.
- **Filtering by file type.** See Alternatives.
- **Directories and globs.** See Alternatives.
- **New URLs and commands.** The assistant attaches files, and attaches again
  what the user already attached.
- **Other binary kinds as native content.** A PDF is recorded as a resource and
  read by the model as a placeholder.
- **Files outside the workspace.**

## Risks and Open Questions

- **How Safari's tool behaves.** That it saves to a path the caller names comes
  from use in this project; Apple's documentation does not list the tool's
  parameters.
  If it also returns an `image` block, [RFD 141] alone covers Safari, and this
  tool still serves tools that only write files.
- **Where the file is written.** The file has to be inside the workspace and
  under a granted directory.
  A tool that can only save elsewhere is out of reach.
- **A declared file that is gone.** A fork that drops the turn in which a
  screenshot was attached resolves the declared file again ([RFD 065]), and by
  then the file can have changed or been deleted.
  An attachment the user declared behaves the same way.
- **A configuration change inside a turn.** The Host appends a `ConfigDelta`
  between tool call cycles.
  It changes only the list of attachments, which the turn in progress does not
  read.
- **File names with glob characters.** A file whose name contains `*`, `?`, or
  `[` cannot be attached, because the file handler reads the name as a pattern.
  Single-URI resolution ([RFD 065]) can take the path as written and lift this.
- **A file that is still being written.** The tool reads whatever is on disk.
  A screenshot tool that returns before it finishes writing produces a failed
  image check, not a wrong image.

## Implementation Plan

### Phase 1: Files

Register the tool, check `access.fs` through the context [RFD 146] gives a
built-in tool, and resolve `file` URIs through the file handler.
Refuse a directory and a glob pattern.
Record the resources in the tool call response, and the declaration in a
`ConfigDelta` when the recorded response holds the resource.
Test that content edited out of the result is not re-attached by the next query.
Text files work from here.
An image is delivered once [RFD 141] Phase 3 lands, and reads as a placeholder
until then.

Depends on [RFD 142] Phase 2, [RFD 143] Phase 3, [RFD 065] Phase 3, and [RFD
146] Phase 2.

### Phase 2: Attaching again across schemes

Accept a URI of any scheme that the conversation declares as an attachment.

Depends on Phase 1.

## References

- [RFD 058]: The tool output format for local tools.
- [RFD 065]: The attachment model: declarations and snapshots.
- [RFD 075]: OS-level enforcement of access grants.
- [RFD 076]: Tool access grants, which supply the directory rules.
- [RFD 078]: Tool config mutation.
- [RFD 115]: Bounded tool output.
- [RFD 141]: Image checks and delivery.
- [RFD 142]: The content types, and where content sits.
- [RFD 143]: Content blocks in tool call responses, and the content mapping.
- [RFD 146]: Access grants for built-in tools.
- [Landlock]: the filesystem rules of Linux's Landlock.
- [Safari MCP server]: the tools Safari's MCP server provides.

[Landlock]: https://docs.kernel.org/userspace-api/landlock.html
[RFD 058]: 058-typed-content-blocks-for-tool-responses.md
[RFD 065]: 065-typed-resource-model-for-attachments.md
[RFD 075]: 075-tool-sandbox-and-access-policy.md
[RFD 076]: 076-tool-access-grants.md
[RFD 078]: 078-tool-config-mutation.md
[RFD 115]: 115-bounded-tool-output.md
[RFD 141]: 141-images-in-tool-call-responses.md
[RFD 142]: 142-shared-content-model.md
[RFD 143]: 143-content-blocks-in-the-conversation-stream.md
[RFD 146]: 146-access-grants-for-built-in-tools.md
[Safari MCP server]: https://developer.apple.com/documentation/safari-developer-tools/connecting-an-ai-agent-to-safari
