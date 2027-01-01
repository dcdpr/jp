//! HTML `<span>` emitters for source-mapped, atom, and unmapped text.

use std::{
    fmt::{self, Write},
    ops::Range,
};

use comrak::html::escape;

use crate::{range::ESCAPED_PIPE, syntax::Token};

/// Emits rendered text either wrapped in source-mapped `<span>` elements or as
/// plain escaped text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Spans {
    /// Omit source-mapping `<span>` wrappers and emit escaped text directly.
    pub omitted: bool,
}

impl Spans {
    /// Write `text[range]` as a `<span data-s=".." data-e="..">` whose text
    /// matches the source slice character for character.
    pub(crate) fn mapped(
        self,
        out: &mut dyn Write,
        text: &str,
        range: Range<usize>,
    ) -> fmt::Result {
        if range.is_empty() {
            return Ok(());
        }
        if self.omitted {
            return escape(out, &text[range]);
        }

        write!(
            out,
            "<span data-s=\"{}\" data-e=\"{}\">",
            range.start, range.end
        )?;
        escape(out, &text[range])?;
        out.write_str("</span>")
    }

    /// Write a syntax-highlighted code line `text[range]` as mapped token spans
    /// nested inside `TextMate` scope spans.
    ///
    /// Adjacent tokens share outer scope spans.
    /// All scope spans opened on the line close at the end of the line so each
    /// line is self-contained.
    /// `tokens` must cover the line in order by byte offset within the line.
    pub(crate) fn highlighted(
        self,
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
            self.mapped(out, text, at)?;
        }
        for _ in open {
            out.write_str("</span>")?;
        }

        Ok(())
    }

    /// Write `shown` as a `<span data-s=".." data-e=".." data-atom>`
    /// representing `range` as an indivisible unit.
    pub(crate) fn atom(self, out: &mut dyn Write, range: Range<usize>, shown: &str) -> fmt::Result {
        if self.omitted {
            return escape(out, shown);
        }

        write!(
            out,
            "<span data-s=\"{}\" data-e=\"{}\" data-atom>",
            range.start, range.end
        )?;
        escape(out, shown)?;
        out.write_str("</span>")
    }

    /// Write `shown` as `<span class="unmapped">` without source offsets.
    pub(crate) fn unmapped(self, out: &mut dyn Write, shown: &str) -> fmt::Result {
        if shown.is_empty() {
            return Ok(());
        }
        if self.omitted {
            return escape(out, shown);
        }

        out.write_str("<span class=\"unmapped\">")?;
        escape(out, shown)?;
        out.write_str("</span>")
    }

    /// Write `text[range]` as mapped spans, splitting out any escaped pipe
    /// (`\|`) in a table cell as a `data-atom` span displaying `|`.
    pub(crate) fn source(
        self,
        out: &mut dyn Write,
        text: &str,
        range: Range<usize>,
        in_cell: bool,
    ) -> fmt::Result {
        let mut from = range.start;
        if in_cell {
            for (index, _) in text[range.clone()].match_indices(ESCAPED_PIPE) {
                let pipe = range.start + index;
                self.mapped(out, text, from..pipe)?;
                self.atom(out, pipe..pipe + ESCAPED_PIPE.len(), "|")?;
                from = pipe + ESCAPED_PIPE.len();
            }
        }

        self.mapped(out, text, from..range.end)
    }
}
