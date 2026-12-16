//! ANSI-aware terminal writer with word-wrapping support.
//!
//! [`TerminalWriter`] handles the low-level concerns of writing styled text to
//! a terminal: word-wrapping at a target width, tracking ANSI escape sequences
//! separately from visible text, and managing background fills across line
//! breaks.
//!
//! The AST renderer in [`render`] drives this writer by calling [`output`] for
//! visible text and [`write_escape`] for ANSI codes.
//!
//! [`output`]: TerminalWriter::output
//! [`render`]: crate::render
//! [`write_escape`]: TerminalWriter::write_escape

mod breaks;
mod pending;

use std::{
    fmt::{self, Write},
    mem,
};

use jp_term::{
    ansi::{self, AnsiState, RESET, Segment},
    background::{BackgroundFill, DefaultBackground, line_fill},
    osc::{self, HYPERLINK_END},
};

use self::{breaks::LineBreaks, pending::PendingLine};
use crate::{
    format,
    style::{ElementColor, Intensity, Style},
};

/// A run of the line prefix that is drawn in a style of its own.
struct PrefixSpan {
    /// Byte offset in the prefix where the run starts.
    start: usize,

    /// Byte offset in the prefix just past the run.
    end: usize,

    /// The style the run is drawn in.
    style: Style,
}

/// The text every line opens with: blockquote markers and list indentation.
///
/// A run of the text can be drawn in a style of its own, as the bar of a
/// blockquote is.
pub struct LinePrefix {
    /// The prefix text.
    text: String,

    /// The runs of `text` drawn in their own style, in text order.
    ///
    /// A run not listed here is drawn with whatever attributes are active on
    /// the line it opens.
    spans: Vec<PrefixSpan>,

    /// Stack of `(start_offset, state)` entries for each nested block prefix,
    /// in text order, recording the ANSI attributes active when the block
    /// opened.
    ///
    /// Every line's prefix is drawn using the innermost entry so inline
    /// attributes interrupted by a line break (such as link underlines or
    /// strikethrough) do not bleed onto the prefix.
    states: Vec<(usize, AnsiState)>,
}

impl LinePrefix {
    /// Append `text` to the prefix.
    ///
    /// `style` styles this prefix segment using the same rules as
    /// [`TerminalWriter::write_marker`].
    /// `state` holds the attributes of the enclosing block (such as a
    /// blockquote's background and body color); every line's prefix is drawn in
    /// `state` so continuation markers match the opening line.
    pub(crate) fn push(&mut self, text: &str, style: &Style, state: AnsiState) {
        let start = self.text.len();
        if !style.is_empty() && !text.is_empty() {
            self.spans.push(PrefixSpan {
                start,
                end: start + text.len(),
                style: *style,
            });
        }
        self.states.push((start, state));
        self.text.push_str(text);
    }

    /// Remove the last `size` bytes of the prefix.
    pub(crate) fn pop(&mut self, size: usize) {
        let new_size = self.text.len().saturating_sub(size);
        self.text.truncate(new_size);
        self.spans.retain(|span| span.end <= new_size);
        self.states.retain(|(start, _)| *start < new_size);
    }

    /// Visual width of the prefix in terminal columns.
    pub(crate) fn width(&self) -> usize {
        ansi::visual_width(&self.text)
    }

    /// Render the prefix as a self-contained ANSI string using `base` and
    /// resetting afterward.
    ///
    /// When `marked` is `false`, replaces prefix characters with spaces so only
    /// the column width and background remain.
    fn render(&self, base: &AnsiState, marked: bool) -> String {
        if self.text.is_empty() {
            return String::new();
        }

        let plain = AnsiState::default();
        let body = if marked {
            splice_escapes(&self.text, &self.escapes(base))
        } else {
            " ".repeat(self.width())
        };

        format!(
            "{}{body}{}",
            plain.transition_to(base),
            base.transition_to(&plain)
        )
    }

    /// The escapes that draw the styled runs of the prefix, as byte offsets
    /// into the prefix, for a prefix written while `base` is active.
    fn escapes(&self, base: &AnsiState) -> Vec<(usize, String)> {
        let mut escapes = Vec::with_capacity(self.spans.len() * 2);
        for span in &self.spans {
            let mut state = base.clone();
            marker_style(&span.style).apply(&mut state);
            let open = base.transition_to(&state);
            if open.is_empty() {
                continue;
            }
            escapes.push((span.start, open));
            escapes.push((span.end, state.transition_to(base)));
        }
        escapes
    }
}

/// ANSI-aware terminal writer with word-wrapping support.
#[expect(clippy::struct_excessive_bools)]
pub struct TerminalWriter<'w> {
    /// The output writer.
    output: &'w mut dyn Write,

    /// Buffered current line, flushed on newline or word-wrap.
    ///
    /// Unused when `width` is `0`, where output is written directly to
    /// `output`.
    line: PendingLine,

    /// The last two bytes written (for newline detection).
    window: Vec<u8>,

    /// Accumulated prefix for blockquotes and list indentation.
    pub(crate) prefix: LinePrefix,

    /// Current visual column (ANSI escapes do NOT count).
    pub(crate) column: usize,

    /// Line breaks requested before the next content.
    pub(crate) breaks: LineBreaks,

    /// Whether we are at the beginning of a line.
    pub(crate) begin_line: bool,

    /// Whether we are at the beginning of content (for list marker checks).
    pub(crate) begin_content: bool,

    /// Whether line breaks are suppressed (e.g. inside headings).
    pub(crate) no_linebreaks: bool,

    /// Whether the current line's prefix has been written.
    ///
    /// Style escapes are suppressed until the line is opened.
    /// Before the first line break, the terminal holds the writer's initial
    /// state (`default_background`, if set); after any line break, it is in the
    /// default state.
    line_opened: bool,

    /// Whether wrapping is enabled.
    allow_wrap: bool,

    /// Target line width (0 = no wrapping).
    pub(crate) width: usize,

    /// Currently active ANSI attributes.
    ///
    /// This tracks the renderer's intended state: the state implied by every
    /// escape pushed since the last full reset.
    /// It may differ from the terminal's actual state while escapes are still
    /// buffered in [`line`].
    ///
    /// [`line`]: Self::line
    pub(crate) attrs: AnsiState,

    /// The attributes each open [`push_style`] replaced, innermost last.
    ///
    /// [`push_style`]: Self::push_style
    style_stack: Vec<AnsiState>,

    /// Active OSC 8 hyperlink for subsequent output.
    pub(crate) link: OpenLink,

    /// Optional default background color for all content.
    pub(crate) default_background: Option<DefaultBackground>,
}

impl<'w> TerminalWriter<'w> {
    /// Create a new terminal writer.
    ///
    /// `indent` seeds the initial prefix with that many spaces, so every line
    /// of rendered content (paragraphs, headers, list items, blockquotes,
    /// inline-code wrap continuations, and code-block bodies) starts at the
    /// requested visual column.
    /// Used by the streaming buffer to put nested list-item content at its
    /// parent's content column.
    ///
    /// Pre-formatted code-block bodies emitted via [`write_raw`] are indented
    /// to the same column, with visible prefix characters (a blockquote's `>`)
    /// rendered as plain spaces so code is not quote-marked.
    ///
    /// [`write_raw`]: Self::write_raw
    pub(crate) fn new(
        output: &'w mut dyn Write,
        width: usize,
        default_background: Option<&DefaultBackground>,
        indent: usize,
    ) -> Self {
        // Pre-populate attrs so the restore logic keeps the default background
        // active across line breaks.
        let attrs = base_attrs(default_background);
        let default_background = default_background.cloned();

        Self {
            output,
            line: PendingLine::default(),
            window: Vec::with_capacity(2),
            prefix: LinePrefix {
                text: " ".repeat(indent),
                spans: Vec::new(),
                states: Vec::new(),
            },
            column: 0,
            breaks: LineBreaks::default(),
            begin_line: true,
            begin_content: true,
            no_linebreaks: false,
            line_opened: false,
            allow_wrap: width > 0,
            width,
            attrs,
            style_stack: Vec::new(),
            link: OpenLink::default(),
            default_background,
        }
    }

    /// Push `style` onto the active attribute stack until the matching
    /// [`pop_style`].
    ///
    /// [`pop_style`]: Self::pop_style
    pub(crate) fn push_style(&mut self, style: &Style) -> fmt::Result {
        let mut next = self.attrs.clone();
        style.apply(&mut next);

        let escape = self.attrs.transition_to(&next);
        let previous = mem::replace(&mut self.attrs, next);
        self.style_stack.push(previous);

        // A style opened while a line break is pending styles the text after
        // the break, and opening that line brings the terminal to `attrs`.
        // Written now, it would style the end of the current line instead,
        // such as the padding of a fill. Only opening waits: the line break
        // resets the terminal only when `attrs` is active, so a style closed
        // here has to be closed here.
        if self.breaks.is_pending() {
            return Ok(());
        }
        self.write_style_escape(&escape)
    }

    /// Restore the attributes replaced by the matching [`push_style`].
    ///
    /// [`push_style`]: Self::push_style
    pub(crate) fn pop_style(&mut self) -> fmt::Result {
        let Some(previous) = self.style_stack.pop() else {
            return Ok(());
        };

        let escape = self.attrs.transition_to(&previous);
        self.attrs = previous;
        self.write_style_escape(&escape)
    }

    /// Emit `escape` for an `attrs` transition on the current line.
    ///
    /// If the current line has not been opened yet, this is a no-op:
    /// [`open_line`] writes the prefix first and then transitions the terminal
    /// to `attrs`.
    ///
    /// [`open_line`]: Self::open_line
    fn write_style_escape(&mut self, escape: &str) -> fmt::Result {
        if !self.line_opened {
            return Ok(());
        }
        self.write_escape(escape)
    }

    /// Write a block marker (list bullet, quote bar, or heading `#` prefix).
    ///
    /// Empty markers emit nothing.
    /// An empty `style` inherits the active attributes; a non-empty `style`
    /// replaces foreground and text attributes while preserving the active
    /// background.
    pub(crate) fn write_marker(&mut self, marker: &str, style: &Style) -> fmt::Result {
        if marker.is_empty() {
            return Ok(());
        }
        if style.is_empty() {
            return self.output(marker, false);
        }

        // Flush pending line breaks and open the line (including its prefix)
        // before pushing the marker's style, so the style escapes do not land
        // on the preceding line or wrap the prefix.
        self.flush_line_breaks()?;
        self.open_line()?;
        self.push_style(&marker_style(style))?;
        self.output(marker, false)?;
        self.pop_style()
    }

    /// Emit an ANSI escape sequence at the current output position.
    ///
    /// When wrapping is enabled, the escape is buffered in `line` at the
    /// current text offset and spliced in when the line is flushed or wrapped.
    /// When `width` is `0`, it is written directly to `output`.
    /// Empty strings are ignored.
    pub(crate) fn write_escape(&mut self, code: &str) -> fmt::Result {
        if code.is_empty() {
            return Ok(());
        }

        if self.width == 0 {
            self.output.write_str(code)
        } else {
            self.line.push_escape(code.to_owned());
            Ok(())
        }
    }

    /// Write pre-styled text (such as a rendered table) without wrapping.
    ///
    /// Pending line breaks and the current line's prefix are emitted before
    /// each escape sequence so escapes do not bleed onto the preceding line or
    /// the prefix.
    pub(crate) fn write_with_escapes(&mut self, s: &str) -> fmt::Result {
        for segment in ansi::segments(s) {
            match segment {
                Segment::Text(text) => self.output(text, false)?,
                Segment::Escape(escape) => {
                    self.flush_line_breaks()?;
                    self.open_line()?;
                    self.write_escape(escape)?;
                }
            }
        }
        Ok(())
    }

    /// Write the buffered line (with spliced escapes) to `output`.
    ///
    /// Callers must push a trailing `RESET` before flushing whenever `attrs` is
    /// active, so the next pending line starts in the default state.
    fn flush_line(&mut self) -> fmt::Result {
        let line = self.line.take();
        self.output.write_str(&line)
    }

    /// Soft-wrap the pending line at its last breakable space.
    ///
    /// Emits the head (closing any open hyperlink, filling the background, and
    /// resetting active attributes), then starts a new pending line with the
    /// prefix followed by the restored attributes, hyperlink, and tail.
    fn wrap_break(&mut self) -> fmt::Result {
        let wrap = self.line.wrap();
        self.output.write_str(&wrap.head)?;

        if wrap.link.is_some() {
            self.output.write_str(HYPERLINK_END)?;
        }

        // `self.column` includes the tail, so temporarily set it to the head's
        // visual width for the line-fill calculation. `wrap.head` already
        // includes the prefix, so it starts at column 0.
        let saved_column = self.column;
        self.column = ansi::advance_column(0, &wrap.head);
        self.emit_line_fill_direct()?;
        self.column = saved_column;
        if wrap.attrs.is_active() {
            self.output.write_str(RESET)?;
        }
        self.output.write_str("\n")?;

        // Draw the prefix in the innermost block's attributes, then re-establish
        // the styling that was active at the break. The tail's own escapes
        // take it from there.
        let prefix_attrs = prefix_attrs(&self.prefix, self.default_background.as_ref());
        let mut escapes = Vec::new();
        if prefix_attrs.is_active() {
            escapes.push((0, prefix_attrs.restore_sequence()));
        }
        escapes.extend(self.prefix.escapes(&prefix_attrs));
        let resume = prefix_attrs.transition_to(&wrap.attrs);
        if !resume.is_empty() {
            escapes.push((self.prefix.text.len(), resume));
        }
        if let Some(start) = wrap.link {
            escapes.push((self.prefix.text.len(), start));
        }
        self.line.append(&self.prefix.text, escapes);
        self.line.append(&wrap.tail, wrap.tail_escapes);

        // `wrap.tail` does not include the prefix, so measure its width
        // starting from the prefix column.
        self.column = ansi::advance_column(self.prefix.width(), &wrap.tail);
        self.line_opened = true;
        self.begin_line = false;
        self.begin_content = false;

        Ok(())
    }

    /// Write visible content, updating window and column.
    fn write_visible(&mut self, s: &str) -> fmt::Result {
        if s.is_empty() {
            return Ok(());
        }

        // Maintain a window of the last 2 bytes.
        if s.len() > 1 {
            self.window.clear();
            self.window.extend_from_slice(&s.as_bytes()[s.len() - 2..]);
        } else {
            if self.window.len() == 2 {
                self.window.remove(0);
            }
            self.window.push(s.as_bytes()[0]);
        }

        let last_was_cr = self.window.last() == Some(&b'\n');
        if let Some(escape) = self.link.escape_before(last_was_cr) {
            self.write_escape(&escape)?;
        }

        if self.width == 0 {
            if last_was_cr {
                self.emit_line_fill_direct()?;
                if self.attrs.is_active() {
                    self.output.write_str(RESET)?;
                }
            }
            self.output.write_str(s)?;
        } else if last_was_cr {
            self.emit_line_fill()?;
            if self.attrs.is_active() {
                self.line.push_escape(RESET.to_owned());
            }
            self.flush_line()?;
            self.output.write_str(s)?;
        } else {
            self.line.push_str(s);
        }

        if last_was_cr {
            self.column = 0;
            self.line_opened = false;
            self.begin_line = true;
            self.begin_content = true;
        }

        Ok(())
    }

    /// Open the current line with the prefix and transition the terminal to
    /// `attrs`, advancing `column` past the prefix.
    ///
    /// No-op if the line is already open.
    fn open_line(&mut self) -> fmt::Result {
        let attrs = self.attrs.clone();
        self.open_line_in(&attrs)
    }

    /// Open the current line with the accumulated prefix (blockquote markers,
    /// list indentation) and transition the terminal to `state`, advancing
    /// `column` past the prefix.
    ///
    /// The prefix is drawn in the innermost block's attributes so inline styles
    /// active in `state` (such as inline code or link underlines) do not bleed
    /// onto the prefix.
    /// No-op if the line is already open.
    fn open_line_in(&mut self, state: &AnsiState) -> fmt::Result {
        if self.line_opened {
            return Ok(());
        }

        // Before any output is written, no line break has reset the terminal,
        // so it still holds the writer's initial background state.
        let from = if self.window.is_empty() {
            base_attrs(self.default_background.as_ref())
        } else {
            AnsiState::default()
        };

        if self.prefix.text.is_empty() {
            let escape = from.transition_to(state);
            self.write_escape(&escape)?;
        } else {
            let base = prefix_attrs(&self.prefix, self.default_background.as_ref());
            let mut escapes = vec![(0, from.transition_to(&base))];
            escapes.extend(self.prefix.escapes(&base));
            escapes.push((self.prefix.text.len(), base.transition_to(state)));
            escapes.retain(|(_, code)| !code.is_empty());

            if self.width == 0 {
                self.output
                    .write_str(&splice_escapes(&self.prefix.text, &escapes))?;
            } else {
                self.line.append(&self.prefix.text, escapes);
            }
            self.window.clear();
            let prefix_bytes = self.prefix.text.as_bytes();
            let start = prefix_bytes.len().saturating_sub(2);
            self.window.extend_from_slice(&prefix_bytes[start..]);
        }

        self.column = self.prefix.width();
        self.line_opened = true;
        Ok(())
    }

    /// Emit the background fill for the current line into the pending line.
    fn emit_line_fill(&mut self) -> fmt::Result {
        self.emit_fill(false)
    }

    /// Emit the background fill for the current line directly to `output`.
    ///
    /// Used when the pending line has already been flushed (or wrapping is
    /// disabled).
    fn emit_line_fill_direct(&mut self) -> fmt::Result {
        self.emit_fill(true)
    }

    /// Extend the active background to the end of the current line.
    ///
    /// The fill itself comes from [`line_fill`], the single interpretation of
    /// [`BackgroundFill`].
    /// The background escape always precedes it so a temporary background
    /// (inline code, say) can't bleed into the fill.
    ///
    /// `direct` selects the sink: `output` when the pending line has already
    /// been flushed, or the buffered `line` otherwise.
    fn emit_fill(&mut self, direct: bool) -> fmt::Result {
        let Some(ref bg) = self.default_background else {
            return Ok(());
        };

        let fill = line_fill(bg.fill, self.column);
        if fill.is_empty() {
            return Ok(());
        }

        let bg_escape = format!("\x1b[{}m", bg.param());
        // `\x1b[K` is an escape, not content: it advances no column. Padding
        // spaces do, and the column has to follow them so a later fill on the
        // same line doesn't pad twice.
        let advances = !matches!(bg.fill, BackgroundFill::Terminal);

        if direct {
            self.output.write_str(&bg_escape)?;
            self.output.write_str(&fill)?;
        } else {
            self.write_escape(&bg_escape)?;
            if advances {
                self.line.push_str(&fill);
            } else {
                self.write_escape(&fill)?;
            }
        }

        if advances {
            self.column += fill.chars().count();
        }

        Ok(())
    }

    /// Output visible text with optional wrapping support.
    pub(crate) fn output(&mut self, s: &str, wrap: bool) -> fmt::Result {
        let bytes = s.as_bytes();
        let wrap = self.allow_wrap && wrap && !self.no_linebreaks;

        self.flush_line_breaks()?;

        let mut it = s.char_indices();

        while let Some((i, c)) = it.next() {
            if self.begin_line {
                self.open_line()?;
            }

            if c == ' ' && wrap {
                if !self.begin_line {
                    self.line.mark_breakable();
                    self.write_visible(" ")?;
                    self.column += 1;
                    self.begin_line = false;
                    self.begin_content = false;
                    // Skip extra spaces.
                    while let Some((_, ' ')) = it.clone().next() {
                        it.next();
                    }
                }
            } else if bytes[i] == b'\n' {
                self.write_visible("\n")?;
            } else {
                let cs = c.to_string();
                self.write_visible(&cs)?;
                // Per-char width: O(1). May be off by 1 for VS16/ZWJ
                // sequences, but measuring the whole pending line here
                // would be O(n) per char → O(n²) per line.
                // A tab is measured as the cursor move the display makes, since
                // `UnicodeWidthChar` reports no width for it at all.
                if c == '\t' {
                    self.column = (self.column / ansi::TAB_STOP + 1) * ansi::TAB_STOP;
                } else {
                    self.column += unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
                }
                self.begin_line = false;
                self.begin_content = self.begin_content && bytes[i].is_ascii_digit();
            }

            // Check if we need to wrap.
            if self.width > 0
                && self.column > self.width
                && !self.begin_line
                && self.line.can_wrap()
            {
                self.wrap_break()?;
            }
        }

        Ok(())
    }

    /// Emit any pending line breaks queued since the last write.
    ///
    /// [`output`] flushes line breaks automatically; call this directly before
    /// modifying attributes so the attribute change lands on the new line
    /// rather than the previous one.
    ///
    /// [`output`]: Self::output
    pub(crate) fn flush_line_breaks(&mut self) -> fmt::Result {
        let count = self.breaks.take();
        let mut last_crs_consume = self
            .window
            .iter()
            .rev()
            .take_while(|&&b| b == b'\n')
            .count();
        for index in 0..count {
            let more_follow = index + 1 < count;

            // Nothing was written yet, so there is no line to end.
            if self.window.is_empty() {
                continue;
            }

            // Blank lines between blocks keep the block prefix (such as a
            // blockquote bar) in the block's own attributes, excluding any
            // active inline styles that would otherwise style background-fill
            // padding.
            let blank = prefix_attrs(&self.prefix, self.default_background.as_ref());

            // A trailing newline already in the output satisfies one requested
            // break; any following blank line still needs the prefix.
            if last_crs_consume > 0 {
                last_crs_consume -= 1;
                if more_follow {
                    self.open_line_in(&blank)?;
                }
                continue;
            }

            self.write_visible("\n")?;
            if more_follow {
                self.open_line_in(&blank)?;
            }
        }

        Ok(())
    }

    /// Write pre-formatted content directly to output, bypassing wrapping.
    ///
    /// Flushes the pending line first, emits pending newlines, then writes `s`
    /// directly.
    /// Each line is indented to the current prefix column (see [`new`]).
    /// Resets line tracking state afterward (column, `begin_line`, window).
    ///
    /// When a default background is active, the background escape is injected
    /// at the start of each line and line-fill is applied before each newline,
    /// so syntax-highlighted code blocks inherit the reasoning background.
    ///
    /// With `shading`, `s` is a code block shown on that background in place of
    /// its fences: see [`shaded_block`].
    ///
    /// [`new`]: Self::new
    pub(crate) fn write_raw(
        &mut self,
        s: &str,
        shading: Option<&DefaultBackground>,
    ) -> fmt::Result {
        if !self.line.is_empty() {
            self.flush_line()?;
        }

        // Emit pending newlines with line fill when background is active.
        for _ in 0..self.breaks.take() {
            if self.default_background.is_some() {
                self.emit_line_fill_direct()?;
                if self.attrs.is_active() {
                    self.output.write_str(RESET)?;
                }
            }
            self.output.write_str("\n")?;
        }

        let default_background = self.default_background.as_ref();
        let body = match shading {
            Some(background) => shaded_block(
                s,
                background,
                &self.prefix,
                &prefix_attrs(&self.prefix, default_background),
            ),
            None => indented_block(s, self.prefix.width(), default_background),
        };
        self.output.write_str(&body)?;

        self.column = 0;
        self.line_opened = false;
        self.begin_line = true;
        self.begin_content = true;
        self.window.clear();
        self.window.push(b'\n');

        Ok(())
    }

    /// Flush remaining content and finalize output.
    ///
    /// Emits line fill, resets ANSI attributes, and ensures output ends with a
    /// newline.
    pub(crate) fn finish(&mut self) -> fmt::Result {
        debug_assert!(
            self.style_stack.is_empty(),
            "every push_style needs a matching pop_style"
        );
        debug_assert!(
            self.link.start.is_none(),
            "every hyperlink needs to be ended"
        );
        let end = self.link.set(None);
        self.write_escape(end)?;

        if !self.line.is_empty() {
            self.emit_line_fill()?;
            if self.attrs.is_active() {
                self.line.push_escape(RESET.to_owned());
            }
            self.flush_line()?;
        } else if self.default_background.is_some() {
            self.emit_line_fill_direct()?;
            if self.attrs.is_active() {
                self.output.write_str(RESET)?;
            }
        }

        if !self.window.is_empty() && self.window.last() != Some(&b'\n') {
            self.output.write_str("\n")?;
        }

        Ok(())
    }
}

impl Write for TerminalWriter<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.output(s, false)
    }
}

/// Active OSC 8 hyperlink state for a [`TerminalWriter`].
///
/// The hyperlink is closed before every line break and reopened before the next
/// visible character, so it never covers line prefixes, background fill, or
/// newlines.
#[derive(Default)]
pub struct OpenLink {
    /// OSC 8 start sequence for the active hyperlink, if any.
    start: Option<String>,

    /// Whether `start` has been emitted on the current line.
    on_line: bool,
}

impl OpenLink {
    /// Set the active OSC 8 hyperlink to `uri`, or clear it with `None`.
    ///
    /// Control characters are stripped from `uri`.
    /// Returns [`HYPERLINK_END`] if the previous hyperlink was emitted on the
    /// current line, or `""` otherwise.
    /// The new hyperlink is emitted before the next visible character.
    pub(crate) fn set(&mut self, uri: Option<&str>) -> &'static str {
        let end = self.suspend();
        self.start = uri.map(osc::hyperlink_start);
        end
    }

    /// Temporarily deactivate the active hyperlink until [`resume`] is called.
    ///
    /// Text written while paused is excluded from the hyperlink.
    /// Returns the saved start sequence to pass back to [`resume`], along with
    /// [`HYPERLINK_END`] if the hyperlink was open on the current line (or `""`
    /// otherwise).
    ///
    /// [`resume`]: Self::resume
    pub(crate) fn pause(&mut self) -> (Option<String>, &'static str) {
        let end = self.suspend();
        (self.start.take(), end)
    }

    /// Restore a hyperlink saved by [`pause`].
    ///
    /// The hyperlink reopens before the next visible character.
    ///
    /// [`pause`]: Self::pause
    pub(crate) fn resume(&mut self, link: Option<String>) {
        self.start = link;
    }

    /// Return the escape sequence to emit before a line break (`line_break =
    /// true`) or before a visible character (`line_break = false`).
    ///
    /// A line break closes the hyperlink on the current line while keeping it
    /// active for the next line.
    /// A visible character emits the start sequence if the hyperlink is active
    /// and has not yet been opened on this line.
    fn escape_before(&mut self, line_break: bool) -> Option<String> {
        if line_break {
            let end = self.suspend();
            return (!end.is_empty()).then(|| end.to_owned());
        }
        if self.on_line {
            return None;
        }

        let start = self.start.clone()?;
        self.on_line = true;
        Some(start)
    }

    /// Return [`HYPERLINK_END`] if the hyperlink is open on the current line,
    /// marking it closed for this line, or `""` otherwise.
    fn suspend(&mut self) -> &'static str {
        if mem::take(&mut self.on_line) {
            HYPERLINK_END
        } else {
            ""
        }
    }
}

/// Return the [`AnsiState`] used to draw `prefix`.
///
/// Uses the innermost block state recorded on `prefix`, falling back to the
/// writer's initial state (`default_background` only) when no block state is
/// present.
/// Inline attributes active on the line (such as underlines or inline code
/// backgrounds) are excluded.
fn prefix_attrs(prefix: &LinePrefix, default_background: Option<&DefaultBackground>) -> AnsiState {
    prefix.states.last().map_or_else(
        || base_attrs(default_background),
        |(_, state)| state.clone(),
    )
}

/// Return the initial [`AnsiState`] for a writer (`default_background` only, if
/// configured).
fn base_attrs(default_background: Option<&DefaultBackground>) -> AnsiState {
    default_background.map_or_else(AnsiState::default, |background| AnsiState {
        background: Some(background.param()),
        ..AnsiState::default()
    })
}

/// Pre-formatted lines indented to `prefix_width`, on `default_background`.
///
/// Visible prefix characters, such as a blockquote's `> `, are reproduced as
/// spaces: only the column is kept.
/// With a default background, the spaces sit after each line's background
/// escape, so the indentation is shaded too.
fn indented_block(
    s: &str,
    prefix_width: usize,
    default_background: Option<&DefaultBackground>,
) -> String {
    // The fill is told which column each line starts at, before the indent is
    // added.
    let body = default_background.map_or_else(
        || s.to_owned(),
        |background| format::apply_line_background(s, Some(background), prefix_width),
    );

    indent_to_column(&body, prefix_width)
}

/// Format a rendered code block on `background` with each line's attributes
/// closed before its newline.
///
/// The opening and closing lines (which replace the fences) include `prefix`
/// with its markers (such as quote bars); interior code lines replace the
/// prefix with spaces of the same width so copied code contains no markers.
/// `background` begins after the prefix on every line.
fn shaded_block(
    s: &str,
    background: &DefaultBackground,
    prefix: &LinePrefix,
    base: &AnsiState,
) -> String {
    let shaded = format::shade_code(s, background, prefix.width());
    let lines: Vec<&str> = shaded.split_inclusive('\n').collect();
    let last = lines.len().saturating_sub(1);

    let marked = prefix.render(base, true);
    let blank = prefix.render(base, false);

    let mut out = String::with_capacity(shaded.len());
    for (index, line) in lines.iter().enumerate() {
        let fence = index == 0 || index == last;
        out.push_str(if fence { &marked } else { &blank });
        out.push_str(line);
    }
    out
}

/// The style a marker styled with `style` is drawn in, applied on top of the
/// attributes of the text the marker sits in.
///
/// Every attribute `style` leaves unset is reset to the terminal's plain one,
/// apart from the background, which is kept so the marker stays inside any
/// shaded region.
/// A foreground or intensity that `style` sets to `Inherit` is kept as well.
fn marker_style(style: &Style) -> Style {
    Style {
        fg: Some(ElementColor::Default),
        bg: None,
        intensity: Some(Intensity::Normal),
        italic: Some(false),
        underline: Some(false),
        strikethrough: Some(false),
    }
    .overlay(*style)
}

/// `text` with each escape inserted ahead of the byte at its offset.
///
/// `escapes` must be ordered by offset.
/// An escape at the end of `text` follows the text.
/// The first escape past the end stops the insertion: that escape and the ones
/// after it belong to text beyond `text`.
fn splice_escapes(text: &str, escapes: &[(usize, String)]) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    let mut written = 0;
    for (offset, code) in escapes {
        if *offset > text.len() {
            break;
        }
        if *offset > written {
            out.push_str(&text[written..*offset]);
        }
        out.push_str(code);
        written = *offset;
    }
    if written < text.len() {
        out.push_str(&text[written..]);
    }
    out
}

/// Prepend `indent` spaces before the first visible character of each line.
///
/// ANSI escape sequences are zero-width: the spaces are inserted before the
/// first visible character on a line, not before any leading escapes, so a line
/// that opens with a color or background escape keeps that escape at the very
/// start and the indentation inherits it.
/// Blank lines (a bare newline) get no trailing spaces.
fn indent_to_column(s: &str, indent: usize) -> String {
    if indent == 0 {
        return s.to_string();
    }

    let pad = " ".repeat(indent);
    let mut out = String::with_capacity(s.len() + indent);
    let mut needs_indent = true;
    for segment in ansi::segments(s) {
        match segment {
            Segment::Escape(esc) => out.push_str(esc),
            Segment::Text(text) => {
                for ch in text.chars() {
                    if ch == '\n' {
                        needs_indent = true;
                    } else if needs_indent {
                        out.push_str(&pad);
                        needs_indent = false;
                    }
                    out.push(ch);
                }
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "writer_tests.rs"]
mod tests;
