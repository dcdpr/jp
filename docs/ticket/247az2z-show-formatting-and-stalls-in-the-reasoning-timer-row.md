# Show formatting and stalls in the reasoning timer row

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-12-17
- **Label**: client=cli
- **Label**: package=jp_cli
- **Label**: type=enhancement

While the reasoning timer or window is active, the formatting row and the
waiting row are suppressed because the printer draws one status region at a time
and the reasoning region takes precedence.
So a table buffered for formatting inside reasoning, or a stream that stalls
mid-reasoning, shows nothing beyond `⏱ Reasoning… 4.2s`.

The timer row already belongs to the reasoning region, so the renderer can
display the detail there:

```text
⏱ Reasoning… 4.2s (formatting table, 20 rows)
⏱ Reasoning… 4.2s (waiting for more tokens)
```

With `style.reasoning.window.timer = false`, there is no timer row to display
the detail, and nothing is shown; that stays as designed.

Raised in review of #1460:
<https://github.com/dcdpr/jp/pull/1460#discussion_r4952543859>.
