//! HTML `<span>` emitters for source-mapped, atom, and unmapped text.

use std::{
    fmt::{self, Write},
    ops::Range,
};

use comrak::html::escape;

use crate::{range::ESCAPED_PIPE, syntax::Token};

/// Write `text[range]` as a `<span data-s=".." data-e="..">` whose text matches
/// the source slice character for character.
pub(crate) fn mapped(out: &mut dyn Write, text: &str, range: Range<usize>) -> fmt::Result {
    if range.is_empty() {
        return Ok(());
    }

    write!(
        out,
        "<span data-s=\"{}\" data-e=\"{}\">",
        range.start, range.end
    )?;
    escape(out, &text[range])?;
    out.write_str("</span>")
}

/// Write `text[range]`, a line of code, as a mapped span per token of `tokens`,
/// inside a span per scope the token is in, carrying the scope's classes.
///
/// Tokens that share their outer scopes share the spans of those scopes, and
/// every span the line opens closes at its end, so each line of a block is
/// whole on its own.
/// `tokens` cover the line in order, by their bytes within it.
pub(crate) fn colored(
    out: &mut dyn Write,
    text: &str,
    range: Range<usize>,
    tokens: &[Token],
) -> fmt::Result {
    let mut open: &[String] = &[];
    for token in tokens {
        let shared = open
            .iter()
            .zip(&token.scopes)
            .take_while(|(open, scope)| open == scope)
            .count();
        for _ in shared..open.len() {
            out.write_str("</span>")?;
        }
        for scope in &token.scopes[shared..] {
            out.write_str("<span class=\"")?;
            escape(out, scope)?;
            out.write_str("\">")?;
        }
        open = &token.scopes;

        let at = range.start + token.range.start..range.start + token.range.end;
        mapped(out, text, at)?;
    }
    for _ in open {
        out.write_str("</span>")?;
    }

    Ok(())
}

/// Write `shown` as a `<span data-s=".." data-e=".." data-atom>` representing
/// `range` as an indivisible unit.
pub(crate) fn atom(out: &mut dyn Write, range: Range<usize>, shown: &str) -> fmt::Result {
    write!(
        out,
        "<span data-s=\"{}\" data-e=\"{}\" data-atom>",
        range.start, range.end
    )?;
    escape(out, shown)?;
    out.write_str("</span>")
}

/// Write `shown` as `<span class="unmapped">` without source offsets.
pub(crate) fn unmapped(out: &mut dyn Write, shown: &str) -> fmt::Result {
    if shown.is_empty() {
        return Ok(());
    }

    out.write_str("<span class=\"unmapped\">")?;
    escape(out, shown)?;
    out.write_str("</span>")
}

/// Write `text[range]` as mapped spans, splitting out any escaped pipe (`\|`)
/// in a table cell as a `data-atom` span displaying `|`.
pub(crate) fn source(
    out: &mut dyn Write,
    text: &str,
    range: Range<usize>,
    in_cell: bool,
) -> fmt::Result {
    let mut from = range.start;
    if in_cell {
        for (index, _) in text[range.clone()].match_indices(ESCAPED_PIPE) {
            let pipe = range.start + index;
            mapped(out, text, from..pipe)?;
            atom(out, pipe..pipe + ESCAPED_PIPE.len(), "|")?;
            from = pipe + ESCAPED_PIPE.len();
        }
    }

    mapped(out, text, from..range.end)
}
