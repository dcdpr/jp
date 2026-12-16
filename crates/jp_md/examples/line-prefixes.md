# Inline styles and line prefixes

In every case below, the indent or quote bar that opens a continuation line
keeps its own style (a plain indent, a dim bar) and picks up none of the
underline, strikethrough, or bold of the text it precedes.

## Link label across a line break in a list item

3. **id=4932548165** (ticket, lines 36-37, nit): "GitHub also skips
   `pull_request` workflows when the PR has a merge conflict."

   **Verdict: Accept.** The [events docs] confirm it, so the ticket's list of
   drawbacks should include it.

## Link label wrapped in a list item

- See the [GitHub Actions documentation on events that trigger workflows] for
  details.

## Strikethrough wrapped in a list item

1. The old plan was ~~to relay every event through a second workflow that runs
   with write access~~ dropped.

## Link wrapped in a blockquote

> A quote whose [link label runs long enough to wrap onto the next line] keeps
> its bar plain.

## Bold wrapped in a blockquote

> **This bold sentence runs long enough to wrap onto a second line of the
> quote.**

## Inline code in a link and in strikethrough

The pads around inline code are shaded, but neither underlined nor struck: see
[`pull_request`][GitHub Actions documentation on events that trigger workflows]
and ~~`old_name`~~.

## Nested bullets

- one
  - two
    - three

## Tight and loose lists

- tight one
- tight two

After a tight list.

- loose one

- loose two

  - nested tight a
  - nested tight b

- loose three

## Table in a list item

- A table:

  | Event                                                | Runs on conflict |
  | ---------------------------------------------------- | ---------------- |
  | [`pull_request`][GitHub Actions documentation on events that trigger workflows] | no               |
  | `pull_request_target`                                | yes              |

## Table in a blockquote

>
>
> | a   | b   |
> | --- | --- |
> | c   | d   |

## Code block in a blockquote

>
>
> ```sh
> just test
> ```

## Code block in a tight list item

- step one
  ```sh
  just test
  ```
- step two

[GitHub Actions documentation on events that trigger workflows]: https://docs.github.com/en/actions
[events docs]: https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#pull_request
[link label runs long enough to wrap onto the next line]: https://example.com/quoted
