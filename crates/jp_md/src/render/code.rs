//! Code in the terminal renderer: fenced and indented code blocks, inline code
//! spans, and math spans.

use std::{cmp::max, collections::HashSet, fmt};

use comrak::{
    Node,
    nodes::{NodeCodeBlock, NodeMath},
};
use jp_term::{ansi::AnsiState, background::DefaultBackground};
use syntect::highlighting::Theme;

use super::TerminalFormatter;
use crate::{
    format::{SYNTAXES, escape_tokens, plain_code},
    style::{ElementColor, Style},
};

impl<'a> TerminalFormatter<'a, '_> {
    /// Format a fenced code block node.
    pub(super) fn format_code_block(
        &mut self,
        node: Node<'a>,
        ncb: &NodeCodeBlock,
        entering: bool,
    ) -> fmt::Result {
        if !entering {
            return Ok(());
        }

        self.blankline_before(node);

        let info = &ncb.info;
        let literal = &ncb.literal;

        if let Some(background) = self.options.code_background {
            return self.format_shaded_code_block(literal, info, background);
        }

        let fence_byte = if info.contains('`') { '~' } else { '`' };
        let numticks = max(
            3,
            longest_byte_sequence(literal.as_bytes(), fence_byte as u8) + 1,
        );
        let fence = fence_byte.to_string().repeat(numticks);

        // Opening fence + language tag.
        self.write_delimiter(&fence)?;
        if !info.is_empty() {
            let shown = self.decoded(info);
            let label = self.sheet.code_block.label;
            self.write_styled(&shown, &label)?;
        }
        self.writer.breaks.cr();

        // Content — try syntax highlighting, fall back to plain text.
        if let Some(highlighted) = highlight_code_block(literal, info, self.options.theme) {
            self.writer.write_raw(&highlighted, None)?;
        } else {
            self.writer.output(literal, false)?;
        }

        // Closing fence.
        self.writer.breaks.cr();
        self.write_delimiter(&fence)?;
        self.writer.breaks.blankline();

        Ok(())
    }

    /// Format a code block shaded with `background`, with a shaded line in
    /// place of each fence.
    ///
    /// The first line holds the info string, and is empty without one.
    /// The last line is empty.
    fn format_shaded_code_block(
        &mut self,
        literal: &str,
        info: &str,
        background: &DefaultBackground,
    ) -> fmt::Result {
        let mut content = String::new();
        if !info.is_empty() {
            // The label sits on the code background, so a color it sets to
            // `default` or `inherit` is measured against that background.
            let on_code = AnsiState {
                background: Some(background.param()),
                ..AnsiState::default()
            };
            let label = self.sheet.code_block.label;
            content.push_str(&label.wrap(&self.decoded(info), &on_code));
        }
        content.push('\n');

        match highlight_code_block(literal, info, self.options.theme) {
            Some(highlighted) => content.push_str(&highlighted),
            None => content.push_str(&plain_code(literal, self.options.theme)),
        }
        if !literal.is_empty() && !literal.ends_with('\n') {
            content.push('\n');
        }
        content.push('\n');

        // Start the code block on its own line (even as the first child of a
        // list item), flushing through the writer so existing trailing
        // newlines are respected.
        self.writer.breaks.cr();
        self.writer.flush_line_breaks()?;
        self.writer.write_raw(&content, Some(background))?;
        self.writer.breaks.blankline();

        Ok(())
    }

    /// Format an inline code span.
    pub(super) fn format_code(&mut self, literal: &str, entering: bool) -> fmt::Result {
        if !entering {
            return Ok(());
        }

        self.writer.push_style(&self.sheet.inline_code)?;
        if self.markup.inline_code.is_source() {
            self.write_code_span(literal)?;
        } else {
            // Pad inline code with one space on each side only when it has an
            // explicit background color; otherwise the padding looks like stray
            // spaces.
            let padded = self
                .sheet
                .inline_code
                .bg
                .and_then(ElementColor::color)
                .is_some();
            if padded {
                self.write_code_pad()?;
            }
            self.write_code_literal(literal)?;
            if padded {
                self.write_code_pad()?;
            }
        }
        self.writer.pop_style()
    }

    /// Write a space that pads inline code in place of one of its backticks.
    ///
    /// The pad is drawn on the code background, but without the underline or
    /// strikethrough of the text around the span, as a backtick is, and outside
    /// any hyperlink the span is in.
    fn write_code_pad(&mut self) -> fmt::Result {
        let (link, end) = self.writer.link.pause();
        self.writer.write_escape(end)?;
        self.writer.push_style(&Style {
            underline: Some(false),
            strikethrough: Some(false),
            ..Style::default()
        })?;
        self.writer.output(" ", false)?;
        self.writer.pop_style()?;
        self.writer.link.resume(link);
        Ok(())
    }

    /// Write an inline code span between backticks, as markdown source.
    fn write_code_span(&mut self, literal: &str) -> fmt::Result {
        let ticks = "`".repeat(shortest_unused_sequence(literal.as_bytes(), b'`'));
        let pad = code_span_needs_padding(literal);

        self.write_delimiter(&ticks)?;
        if pad {
            self.writer.output(" ", false)?;
        }
        self.write_code_literal(literal)?;
        if pad {
            self.writer.output(" ", false)?;
        }
        self.write_delimiter(&ticks)
    }

    /// Write the literal of an inline code span, keeping runs of spaces intact.
    ///
    /// A lone space goes through the wrapping path, so a long span still breaks
    /// there: CommonMark reads a line ending inside a span back as a single
    /// space, which leaves the span's content unchanged.
    /// A run of two or more adjacent spaces is content that both collapsing and
    /// breaking would destroy: squeezing the run in a `grep` pattern into a
    /// single space asks for a different match.
    /// A run goes out verbatim and offers no break point.
    fn write_code_literal(&mut self, literal: &str) -> fmt::Result {
        let mut rest = literal;

        while let Some(offset) = rest.find(' ') {
            let (text, tail) = rest.split_at(offset);
            if !text.is_empty() {
                self.writer.output(text, false)?;
            }

            let spaces = tail.bytes().take_while(|&b| b == b' ').count();
            let (run, tail) = tail.split_at(spaces);
            self.writer
                .output(run, spaces == 1 && !self.writer.begin_line)?;
            rest = tail;
        }

        if !rest.is_empty() {
            self.writer.output(rest, false)?;
        }

        Ok(())
    }

    /// Format a math span (`$..$`, `$$..$$`, or ``$`..`$``).
    pub(super) fn format_math(&mut self, math: &NodeMath, entering: bool) -> fmt::Result {
        if !entering {
            return Ok(());
        }

        let delim = if math.dollar_math {
            if math.display_math { "$$" } else { "$" }
        } else {
            "$`"
        };
        let end_delim = if delim == "$`" { "`$" } else { delim };

        self.writer.push_style(&self.sheet.math)?;
        self.writer.output(delim, false)?;
        self.write_code_literal(&math.literal)?;
        self.writer.output(end_delim, false)?;
        self.writer.pop_style()
    }
}

/// Whether a code span written between backticks needs a space inside each
/// delimiter to read back as `literal`.
///
/// An empty literal, and one that starts or ends with a backtick, needs the
/// space to keep the delimiters apart.
/// A literal that starts or ends with a space needs it unless it is whitespace
/// only: CommonMark strips one space from each end of a span that has a space
/// at both ends and is not made of spaces alone.
fn code_span_needs_padding(literal: &str) -> bool {
    if literal.is_empty() || literal.starts_with('`') || literal.ends_with('`') {
        return true;
    }

    let blank = literal.trim_matches([' ', '\r', '\n']).is_empty();
    !blank && (literal.starts_with(' ') || literal.ends_with(' '))
}

/// Find the longest consecutive sequence of `ch` in `buffer`.
fn longest_byte_sequence(buffer: &[u8], ch: u8) -> usize {
    let mut longest = 0;
    let mut current = 0;
    for &c in buffer {
        if c == ch {
            current += 1;
        } else {
            if current > longest {
                longest = current;
            }
            current = 0;
        }
    }

    max(longest, current)
}

/// Find the shortest sequence length of `f` not present in `buffer`.
fn shortest_unused_sequence(buffer: &[u8], f: u8) -> usize {
    let mut used = HashSet::new();
    let mut current = 0;
    for &c in buffer {
        if c == f {
            current += 1;
        } else {
            if current > 0 {
                used.insert(current);
            }
            current = 0;
        }
    }

    if current > 0 {
        used.insert(current);
    }

    let mut i = 1;
    while used.contains(&i) {
        i += 1;
    }

    i
}

/// Syntax-highlight a code block using `syntect`.
///
/// Returns `Some(highlighted)` on success, or `None` if the language is empty
/// or not recognized.
/// The caller should fall back to plain rendering.
fn highlight_code_block(literal: &str, language: &str, theme: &Theme) -> Option<String> {
    if language.is_empty() {
        return None;
    }

    let syntax = SYNTAXES.find_syntax_by_token(language)?;

    let mut h = syntect::easy::HighlightLines::new(syntax, theme);
    let mut buf = String::new();

    for line in syntect::util::LinesWithEndings::from(literal) {
        let ranges = h.highlight_line(line, &SYNTAXES).ok()?;
        buf.push_str(&escape_tokens(&ranges));
    }

    // Reset colors at the end of the block.
    buf.push_str("\x1b[0m");
    Some(buf)
}

#[cfg(test)]
#[path = "code_tests.rs"]
mod tests;
