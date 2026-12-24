# Striped tables

A table whose rows wrap. In `source` display every second body row is
striped, so the second column reads as one row per stripe.

| #   | Principle            | JP today                                                                                | Verdict                                                                  |
| --- | -------------------- | --------------------------------------------------------------------------------------- | ------------------------------------------------------------------------ |
| 1   | Backpressure         | Provider side has D59 and RFD 129; nothing shows how much agent output is waiting on the user | Limiter belongs in the outer script; JP owes it stable machine output (D34) |
| 2   | One owner per output | Conversation lock, per-checkout isolation (113/114), read-only sub-agent profiles in 051 | Aligned                                                                  |
| 3   | Small steps          | Turns are small by default                                                              | Aligned                                                                  |
| 4   | Visible state        | `jp conversation ls` and the session record show what runs where                         | Aligned, with the session record retention in RFD 130 still to land      |

A table whose rows all fit is left unstriped by `auto`:

| Name  | Value |
| ----- | ----- |
| alpha | 1     |
| beta  | 2     |
| gamma | 3     |

> A quoted table keeps the quote marker on the background around it, and
> starts each stripe at the first `|`:
>
> | Step | What happens                                                         |
> | ---- | -------------------------------------------------------------------- |
> | one  | The table is laid out and every cell is wrapped to its column width   |
> | two  | Every second body row is drawn on the stripe background               |
> | three | The stripe ends at the last border and the quote background resumes |

- A table in a list item:

  | Setting         | Effect                                                         |
  | --------------- | -------------------------------------------------------------- |
  | `stripe`        | Which tables are striped: `always`, `auto`, or `off`            |
  | `stripe_bg`     | The stripe color; `inherit` keeps the background under the table |
  | `stripe_border` | The border style of a striped row, laid over `border`           |

Inline code and links in a striped row return to the stripe, not to the
background under the table:

| Crate     | Role                                                                                   |
| --------- | -------------------------------------------------------------------------------------- |
| `jp_md`   | Lays out the table and wraps its cells, see [the table module](https://jp.computer/md)  |
| `jp_term` | Blends the stripe color with `Color::blend` and maps it to the palette with `to_ansi256` |
| `jp_cli`  | Reads `style.markdown.elements.table` into the style sheet the renderer uses             |
