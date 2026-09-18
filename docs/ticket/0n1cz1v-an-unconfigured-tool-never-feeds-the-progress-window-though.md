# An unconfigured tool never feeds the progress window, though `print_stderr` defaults to true

- **Status**: Todo
- **Kind**: Bug
- **Authors**: jp
- **Date**: 2026-09-18
- **Label**: client=cli
- **Label**: domain=tooling
- **Label**: package=jp_cli
- **Label**: package=jp_config
- **Label**: type=bug

`style.print_stderr` decides whether a tool's stderr feeds the progress window
while it runs.
Its documented default is `true`:

```rust
/// Whether this tool's stderr feeds the progress window while it runs.
///
/// Defaults to `true`.
#[setting(default = true)]
pub print_stderr: bool,
```

A tool with no entry under `conversation.tools` never gets one.
`stderr_sink` (`crates/jp_cli/src/cmd/query/tool/coordinator.rs`) reads the
field through `ToolsConfig::get`, which returns `None` for an unnamed tool, and
the `?` turns that into "no sink":

```rust
fn stderr_sink(renderer: &ToolRenderer, tools_config: &ToolsConfig, tool_name: &str)
    -> Option<StderrSink>
{
    if !tools_config.get(tool_name)?.style().print_stderr {
        return None;
    }
    ...
}
```

So the window is off for exactly the tools most likely to be chatty on stderr —
the ones an MCP server supplies, which nothing names under `conversation.tools`
— and `conversation.tools.'*'.style.print_stderr = true` cannot turn it on
either.

## Why this was not fixed alongside the sibling sites

The same root cause was fixed for `hidden`, `inline_results`,
`results_file_link` and `parameters`, by routing them through a new
`ToolsConfig::style(name)` accessor that falls back to the `'*'` block.
Those four have the same value in the `'*'` block and in `Default`, so the
change was invisible to anyone who had not written a `'*'` block.

`print_stderr` is the one field whose declared default (`true`) differs from
`Default` (`false`).
Routing it through the accessor therefore also flips the no-config baseline:
every previously silent tool would start painting rows in the progress window.
That is a user-visible change worth making on purpose rather than as a side
effect, which is why it is here.

## Directions

1. **Honour the declared default.** Change `stderr_sink` to
   `tools_config.style(tool_name).print_stderr`.
   The field then means what its doc says, and `'*'` can turn it off globally.
   Chattier default output.

2. **Change the declared default to `false`.** Makes the current behaviour
   correct and the doc true, but inverts the intent: the key exists to keep
   *one* noisy tool out of the window, which only makes sense if the window is
   on by default.

Direction 1 looks right, but it needs someone to look at what a real run with
several MCP servers actually renders before it lands.

## Acceptance

- An unconfigured tool's stderr behaviour matches `style.print_stderr`'s
  documented default, whichever default that ends up being.
- `conversation.tools.'*'.style.print_stderr` reaches a tool with no entry of
  its own.
- A test covers the unnamed-tool case, not just the named one.
