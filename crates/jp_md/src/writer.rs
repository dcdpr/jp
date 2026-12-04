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

use std::{
    cmp::max,
    fmt::{self, Write},
};

use jp_term::{
    ansi::{self, AnsiState, BG_END, RESET, Segment},
    background::{BackgroundFill, DefaultBackground, line_fill},
};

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

/// ANSI-aware terminal writer with word-wrapping support.
#[expect(clippy::struct_excessive_bools)]
pub struct TerminalWriter<'w> {
    /// The output writer.
    output: &'w mut dyn Write,

    /// Buffer containing only visible text (no ANSI escapes).
    /// Flushed on newline or wrap.
    wrap_buffer: String,

    /// ANSI escape sequences keyed by byte offset in `wrap_buffer`.
    /// Each `(offset, code)` means "emit `code` just before the byte at
    /// `offset`".
    /// Offsets equal to `wrap_buffer.len()` are valid.
    escapes: Vec<(usize, String)>,

    /// The last two bytes written (for newline detection).
    window: Vec<u8>,

    /// Byte offset in `wrap_buffer` of the last breakable space.
    last_breakable: usize,

    /// Accumulated prefix for blockquotes and list indentation.
    pub(crate) prefix: String,

    /// The runs of `prefix` drawn in their own style, in prefix order.
    ///
    /// A run not listed here is drawn with whatever attributes are active on
    /// the line it opens.
    prefix_spans: Vec<PrefixSpan>,

    /// Current visual column (ANSI escapes do NOT count).
    pub(crate) column: usize,

    /// Pending newlines to emit.
    pub(crate) need_cr: u8,

    /// Whether we are at the beginning of a line.
    pub(crate) begin_line: bool,

    /// Whether we are at the beginning of content (for list marker checks).
    pub(crate) begin_content: bool,

    /// Whether line breaks are suppressed (e.g. inside headings).
    pub(crate) no_linebreaks: bool,

    /// Whether we are in a tight list item.
    pub(crate) in_tight_list_item: bool,

    /// Whether attrs need restoring after the next prefix write.
    pending_attr_restore: bool,

    /// Whether wrapping is enabled.
    allow_wrap: bool,

    /// Target line width (0 = no wrapping).
    pub(crate) width: usize,

    /// Currently active ANSI attributes.
    ///
    /// This is the renderer's running view of the *intended* state — i.e. the
    /// state implied by every escape ever pushed since the last full reset.
    /// It is not necessarily the state the terminal is in right now: some of
    /// those escapes may still be sitting in [`escapes`], waiting to be
    /// flushed.
    ///
    /// [`escapes`]: Self::escapes
    pub(crate) attrs: AnsiState,

    /// ANSI state at the start of the current `wrap_buffer` batch.
    ///
    /// Replaying every escape in [`escapes`] on top of this state yields
    /// [`attrs`].
    /// Used during wrap-break to reconstruct the state at an arbitrary byte
    /// offset (specifically, at the break point) without losing escapes that
    /// were recorded past it.
    ///
    /// [`attrs`]: Self::attrs
    /// [`escapes`]: Self::escapes
    batch_initial_attrs: AnsiState,

    /// The attributes each open [`push_style`] replaced, innermost last.
    ///
    /// [`push_style`]: Self::push_style
    style_stack: Vec<AnsiState>,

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
        let default_background = default_background.cloned();

        // Pre-populate attrs so the restore logic keeps the default background
        // active across line breaks.
        let attrs = default_background
            .as_ref()
            .map_or_else(AnsiState::default, |bg| AnsiState {
                background: Some(bg.param()),
                ..Default::default()
            });

        Self {
            output,
            wrap_buffer: String::new(),
            escapes: Vec::new(),
            window: Vec::with_capacity(2),
            prefix: " ".repeat(indent),
            prefix_spans: Vec::new(),
            column: 0,
            need_cr: 0,
            last_breakable: 0,
            begin_line: true,
            begin_content: true,
            no_linebreaks: false,
            in_tight_list_item: false,
            pending_attr_restore: false,
            allow_wrap: width > 0,
            width,
            attrs,
            // The terminal starts in default state. The first batch's escapes
            // (including any default-background setup) are responsible for
            // bringing it to `attrs`.
            batch_initial_attrs: AnsiState::default(),
            style_stack: Vec::new(),
            default_background,
        }
    }

    /// Draw everything written until the matching [`pop_style`] in `style`, on
    /// top of the attributes already active.
    ///
    /// [`pop_style`]: Self::pop_style
    pub(crate) fn push_style(&mut self, style: &Style) -> fmt::Result {
        let mut next = self.attrs.clone();
        style.apply(&mut next);
        self.enter_state(next)
    }

    /// Return to the attributes the matching [`push_style`] replaced.
    ///
    /// [`push_style`]: Self::push_style
    pub(crate) fn pop_style(&mut self) -> fmt::Result {
        let Some(previous) = self.style_stack.pop() else {
            return Ok(());
        };

        let escape = self.attrs.transition_to(&previous);
        self.attrs = previous;
        self.write_transition(&escape)
    }

    /// Make `next` the active attributes until the matching [`pop_style`].
    ///
    /// [`pop_style`]: Self::pop_style
    fn enter_state(&mut self, next: AnsiState) -> fmt::Result {
        let escape = self.attrs.transition_to(&next);
        let previous = std::mem::replace(&mut self.attrs, next);
        self.style_stack.push(previous);
        self.write_transition(&escape)
    }

    /// Record the escapes of an attribute change, if it needs any.
    fn write_transition(&mut self, escape: &str) -> fmt::Result {
        if escape.is_empty() {
            return Ok(());
        }
        self.write_escape(escape)
    }

    /// Write a block marker: a list bullet, a quote bar, a heading's `#`s.
    ///
    /// An empty marker writes nothing, its style included.
    /// With an empty `style` the marker is drawn like the text around it.
    /// Any other style is all the marker is drawn with, apart from the
    /// background: the bold or the color of the text it sits in is set aside
    /// for the marker and back in effect after it.
    pub(crate) fn write_marker(&mut self, marker: &str, style: &Style) -> fmt::Result {
        if marker.is_empty() {
            return Ok(());
        }
        if style.is_empty() {
            return self.output(marker, false);
        }

        // The line the marker opens has to exist before its attributes are
        // recorded, or they land at the end of the line before it.
        self.flush_line_breaks()?;
        self.enter_state(marker_state(&self.attrs, style))?;
        self.output(marker, false)?;
        self.pop_style()
    }

    /// Append `text` to the prefix that opens every following line.
    ///
    /// `style` is applied to the run the way [`write_marker`] applies it.
    ///
    /// [`write_marker`]: Self::write_marker
    pub(crate) fn push_prefix(&mut self, text: &str, style: &Style) {
        if !style.is_empty() && !text.is_empty() {
            let start = self.prefix.len();
            self.prefix_spans.push(PrefixSpan {
                start,
                end: start + text.len(),
                style: *style,
            });
        }
        self.prefix.push_str(text);
    }

    /// Remove the last `size` bytes of the prefix.
    pub(crate) fn pop_prefix(&mut self, size: usize) {
        let new_size = self.prefix.len().saturating_sub(size);
        self.prefix.truncate(new_size);
        self.prefix_spans.retain(|span| span.end <= new_size);
    }

    /// The escapes that draw the styled runs of the prefix, as byte offsets
    /// into the prefix, for a prefix written while `base` is active.
    fn prefix_escapes(&self, base: &AnsiState) -> Vec<(usize, String)> {
        let mut escapes = Vec::with_capacity(self.prefix_spans.len() * 2);
        for span in &self.prefix_spans {
            let state = marker_state(base, &span.style);
            let open = base.transition_to(&state);
            if open.is_empty() {
                continue;
            }
            escapes.push((span.start, open));
            escapes.push((span.end, state.transition_to(base)));
        }
        escapes
    }

    /// Visual width of the prefix in terminal columns.
    pub(crate) fn prefix_width(&self) -> usize {
        ansi::visual_width(&self.prefix)
    }

    /// Record an ANSI escape at the current position in the wrap buffer.
    ///
    /// The escape is stored in a side-channel and injected into the output at
    /// the correct byte offset when the buffer is flushed or split by the
    /// wrapping logic.
    pub(crate) fn write_escape(&mut self, code: &str) -> fmt::Result {
        if self.width == 0 {
            self.output.write_str(code)
        } else {
            let offset = self.wrap_buffer.len();
            self.escapes.push((offset, code.to_string()));
            Ok(())
        }
    }

    /// Merge visible text from `wrap_buffer[start..end]` with ANSI escapes that
    /// fall within that byte range.
    fn merge_escapes(&self, start: usize, end: usize) -> String {
        let text = &self.wrap_buffer[start..end];
        let mut result = String::with_capacity(text.len() * 2);
        let mut text_pos = start;
        for (offset, code) in &self.escapes {
            if *offset < start {
                continue;
            }
            if *offset > end {
                break;
            }
            let local = *offset - start;
            let chunk_start = text_pos - start;
            if local > chunk_start {
                result.push_str(&text[chunk_start..local]);
            }
            result.push_str(code);
            text_pos = *offset;
        }
        let chunk_start = text_pos - start;
        if chunk_start < text.len() {
            result.push_str(&text[chunk_start..]);
        }
        result
    }

    /// Flush the entire wrap buffer (with escapes) to the output writer.
    ///
    /// Callers are expected to push a trailing `RESET` escape before flushing
    /// when `attrs` is active, so the terminal state is `default` afterwards.
    /// `batch_initial_attrs` is reset accordingly.
    fn flush_wrap_buffer(&mut self) -> fmt::Result {
        let len = self.wrap_buffer.len();
        let merged = self.merge_escapes(0, len);
        self.output.write_str(&merged)?;
        self.wrap_buffer.clear();
        self.escapes.clear();
        self.batch_initial_attrs = AnsiState::default();
        Ok(())
    }

    /// Soft-wrap the current wrap buffer at `last_breakable`.
    ///
    /// Splits `wrap_buffer` at the last breakable space and starts a fresh line
    /// with the prefix and the remainder.
    /// Escapes are partitioned by their offset:
    ///
    /// - Escapes at offsets `≤ break_pos` are folded into the *first part*
    ///   (already done by [`merge_escapes`]) and replayed onto
    ///   [`batch_initial_attrs`] to derive the attribute state at the break
    ///   point.
    /// - Escapes at offsets `> break_pos` belong to the *rest* and are
    ///   re-anchored onto the new buffer at `prefix.len() + (offset -
    ///   rest_start)`.
    ///   Dropping them — as a previous version of this code did — caused
    ///   mid-line attribute changes (e.g. opening `**`) to bleed back to the
    ///   start of the continuation line.
    ///
    /// [`batch_initial_attrs`]: Self::batch_initial_attrs
    /// [`merge_escapes`]: Self::merge_escapes
    fn wrap_break(&mut self) -> fmt::Result {
        let break_pos = self.last_breakable;
        let rest_start = break_pos + 1;

        // Emit everything up to (and including escapes anchored at) break_pos.
        let first_part = self.merge_escapes(0, break_pos);
        // The column the cursor reaches at the break point, which is where the
        // wrapped line's fill starts. `self.column` still reflects the full
        // unwrapped buffer width, so we can't reuse it here.
        // The prefix is part of `wrap_buffer`, so this line starts at column 0.
        let first_part_width = ansi::advance_column(0, &first_part);
        self.output.write_str(&first_part)?;

        // Partition the escapes:
        //   - `≤ break_pos`: replay onto attrs_at_break.
        //   - `> break_pos`:  carry forward onto the new line.
        let mut attrs_at_break = self.batch_initial_attrs.clone();
        let mut late_escapes: Vec<(usize, String)> = Vec::new();
        for (offset, code) in self.escapes.drain(..) {
            if offset <= break_pos {
                // A recorded escape can be a *compound* sequence: the restore
                // pushed after a previous wrap concatenates one escape per
                // active attribute. Scan the whole string rather than parsing
                // it as a single escape, or every attribute in a compound
                // restore is silently dropped from the reconstructed state.
                attrs_at_break.update_from_str(&code);
            } else {
                let new_offset = self.prefix.len() + (offset - rest_start);
                late_escapes.push((new_offset, code));
            }
        }

        // Temporarily swap `self.column` to the actually-emitted width
        // for the line-fill calculation. Restore after.
        let saved_column = self.column;
        self.column = first_part_width;
        self.emit_line_fill_direct()?;
        self.column = saved_column;
        if attrs_at_break.is_active() {
            self.output.write_str(RESET)?;
        }
        self.output.write_str("\n")?;

        let rest = if rest_start < self.wrap_buffer.len() {
            self.wrap_buffer[rest_start..].to_string()
        } else {
            String::new()
        };
        self.wrap_buffer.clear();

        // Re-establish the styling that was active at break_pos for the new
        // line. Late escapes take it from there.
        let default_param = self
            .default_background
            .as_ref()
            .map(DefaultBackground::param);
        let has_temp_bg = default_param.is_some() && attrs_at_break.background != default_param;

        // The prefix gets the default (reasoning) bg so a temporary bg (e.g.
        // inline code) doesn't bleed into the indentation.
        let mut prefix_attrs = attrs_at_break.clone();
        if has_temp_bg {
            prefix_attrs.background = default_param;
        }

        if prefix_attrs.is_active() {
            self.escapes.push((0, prefix_attrs.restore_sequence()));
        }
        self.escapes.extend(self.prefix_escapes(&prefix_attrs));
        if has_temp_bg {
            // After the prefix, restore the actual attrs (including the
            // temporary bg) for the content. A span on the terminal's own
            // background has none to restore, so the prefix's is closed.
            let mut restore = attrs_at_break.restore_sequence();
            if attrs_at_break.background.is_none() {
                restore.push_str(BG_END);
            }
            self.escapes.push((self.prefix.len(), restore));
        }

        self.wrap_buffer.push_str(&self.prefix);
        self.wrap_buffer.push_str(&rest);
        self.escapes.extend(late_escapes);

        // The terminal is in default state now (either RESET was emitted, or
        // attrs_at_break was already inactive). The new batch's escapes
        // bring it back up to `attrs`.
        self.batch_initial_attrs = AnsiState::default();

        // `rest` carries no prefix of its own, so it advances from the column
        // the freshly written prefix leaves the cursor at.
        self.column = ansi::advance_column(self.prefix_width(), &rest);
        self.last_breakable = 0;
        self.begin_line = false;
        self.begin_content = false;
        self.pending_attr_restore = false;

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

        if self.width == 0 {
            if last_was_cr && self.default_background.is_some() {
                self.emit_line_fill_direct()?;
                if self.attrs.is_active() {
                    self.output.write_str(RESET)?;
                }
                self.output.write_str(s)?;
                if self.attrs.is_active() {
                    self.output.write_str(&self.attrs.restore_sequence())?;
                }
            } else {
                self.output.write_str(s)?;
            }
        } else if last_was_cr {
            self.emit_line_fill()?;
            if self.attrs.is_active() {
                let offset = self.wrap_buffer.len();
                self.escapes.push((offset, RESET.to_string()));
            }
            self.flush_wrap_buffer()?;
            self.output.write_str(s)?;
        } else {
            self.wrap_buffer.push_str(s);
        }

        if last_was_cr {
            self.column = 0;
            self.begin_line = true;
            self.begin_content = true;
            self.last_breakable = 0;
            if self.attrs.is_active() {
                self.pending_attr_restore = true;
            }
        }

        Ok(())
    }

    /// Write the accumulated prefix (blockquote `> `, list indent, etc.).
    fn write_prefix(&mut self) -> fmt::Result {
        if self.prefix.is_empty() {
            return Ok(());
        }

        // Both callers re-open `attrs` before the prefix, so that is the state
        // a styled run departs from and returns to.
        let escapes = self.prefix_escapes(&self.attrs);
        if self.width == 0 {
            self.output
                .write_str(&splice_escapes(&self.prefix, &escapes))?;
        } else {
            let start = self.wrap_buffer.len();
            self.escapes.extend(
                escapes
                    .into_iter()
                    .map(|(offset, code)| (start + offset, code)),
            );
            self.wrap_buffer.push_str(&self.prefix);
        }
        self.window.clear();
        let prefix_bytes = self.prefix.as_bytes();
        let start = prefix_bytes.len().saturating_sub(2);
        self.window.extend_from_slice(&prefix_bytes[start..]);
        Ok(())
    }

    /// Restore active attributes after a line break + prefix.
    fn restore_attrs_after_prefix(&mut self) -> fmt::Result {
        if self.attrs.is_active() {
            let seq = self.attrs.restore_sequence();
            self.write_escape(&seq)?;
        }
        Ok(())
    }

    /// Emit the background fill for the current line into the wrap buffer.
    fn emit_line_fill(&mut self) -> fmt::Result {
        self.emit_fill(false)
    }

    /// Like [`emit_line_fill`] but writes straight to the output writer.
    /// Used in the wrap-break path, where the buffer has already been flushed.
    ///
    /// [`emit_line_fill`]: Self::emit_line_fill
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
    /// `direct` selects the sink: the output writer when the wrap buffer has
    /// already been flushed, the buffer otherwise.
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
                self.wrap_buffer.push_str(&fill);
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
                if self.pending_attr_restore {
                    // Restore ANSI attributes before the prefix so visible
                    // prefix characters (e.g. blockquote '>') get styled.
                    self.restore_attrs_after_prefix()?;
                    self.pending_attr_restore = false;
                }
                self.write_prefix()?;
                self.column = self.prefix_width();
            }

            if c == ' ' && wrap {
                if !self.begin_line {
                    let last_nonspace = self.wrap_buffer.len();
                    self.write_visible(" ")?;
                    self.column += 1;
                    self.begin_line = false;
                    self.begin_content = false;
                    // Skip extra spaces.
                    while let Some((_, ' ')) = it.clone().next() {
                        it.next();
                    }
                    self.last_breakable = last_nonspace;
                }
            } else if bytes[i] == b'\n' {
                self.write_visible("\n")?;
            } else {
                let cs = c.to_string();
                self.write_visible(&cs)?;
                // Per-char width: O(1). May be off by 1 for VS16/ZWJ
                // sequences, but using visual_width(&wrap_buffer) here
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
                && self.last_breakable > 0
            {
                self.wrap_break()?;
            }
        }

        Ok(())
    }

    /// Write the line breaks requested since the last output.
    ///
    /// [`output`] does this ahead of its text, so calling it first only matters
    /// to a caller that changes the attributes in between: a change made before
    /// the line breaks is recorded on the line they end.
    ///
    /// [`output`]: Self::output
    pub(crate) fn flush_line_breaks(&mut self) -> fmt::Result {
        if self.in_tight_list_item && self.need_cr > 1 {
            self.need_cr = 1;
        }

        let mut last_crs_consume = self
            .window
            .iter()
            .rev()
            .take_while(|&&b| b == b'\n')
            .count();
        while self.need_cr > 0 {
            if self.window.is_empty() {
                // nop
            } else if last_crs_consume > 0 {
                last_crs_consume -= 1;
            } else {
                self.write_visible("\n")?;
                if self.need_cr > 1 {
                    if self.pending_attr_restore {
                        self.restore_attrs_after_prefix()?;
                        self.pending_attr_restore = false;
                    }
                    self.write_prefix()?;
                    self.column = self.prefix_width();
                }
            }
            self.need_cr -= 1;
        }

        Ok(())
    }

    /// Request at least one newline before the next content.
    pub(crate) fn cr(&mut self) {
        self.need_cr = max(self.need_cr, 1);
    }

    /// Request a blank line before the next content.
    pub(crate) fn blankline(&mut self) {
        self.need_cr = max(self.need_cr, 2);
    }

    /// Write pre-formatted content directly to output, bypassing wrapping.
    ///
    /// Flushes any pending wrap buffer content first, emits pending newlines,
    /// then writes `s` directly.
    /// Each line is indented to the current prefix column (see [`new`]).
    /// Resets line tracking state afterward (column, `begin_line`, window).
    ///
    /// When a default background is active, the background escape is injected
    /// at the start of each line and line-fill is applied before each newline,
    /// so syntax-highlighted code blocks inherit the reasoning background.
    /// A `background` given here shades the content in place of the default
    /// one, and is closed again at the end of the content.
    ///
    /// [`new`]: Self::new
    pub(crate) fn write_raw(
        &mut self,
        s: &str,
        background: Option<&DefaultBackground>,
    ) -> fmt::Result {
        if !self.wrap_buffer.is_empty() {
            self.flush_wrap_buffer()?;
        }

        // Emit pending newlines with line fill when background is active.
        while self.need_cr > 0 {
            if self.default_background.is_some() {
                self.emit_line_fill_direct()?;
                if self.attrs.is_active() {
                    self.output.write_str(RESET)?;
                }
            }
            self.output.write_str("\n")?;
            self.need_cr -= 1;
        }

        // The body is indented below, after the background is applied, so the
        // fill is told which column each line will end up starting at.
        let prefix_width = self.prefix_width();
        let body = match (background, self.default_background.as_ref()) {
            (Some(bg), _) => format::shade_code(s, bg, prefix_width),
            (None, Some(bg)) => format::apply_line_background(s, Some(bg), prefix_width),
            (None, None) => s.to_string(),
        };

        // Indent each line to the current prefix column. Code content is
        // preformatted, so visible prefix characters (e.g. a blockquote's
        // `> `) are reproduced as plain spaces rather than quote markers —
        // only the column is preserved. List indentation, already spaces,
        // passes through unchanged. With a default background active, the
        // spaces sit after the per-line background escape so the indentation
        // inherits the fill.
        let body = indent_to_column(&body, prefix_width);
        self.output.write_str(&body)?;

        self.column = 0;
        self.begin_line = true;
        self.begin_content = true;
        self.window.clear();
        self.window.push(b'\n');

        // The raw content likely ends with RESET, so subsequent output
        // calls need to re-establish active attrs.
        if self.attrs.is_active() {
            self.pending_attr_restore = true;
        }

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

        if !self.wrap_buffer.is_empty() {
            self.emit_line_fill()?;
            if self.attrs.is_active() {
                let offset = self.wrap_buffer.len();
                self.escapes.push((offset, RESET.to_string()));
            }
            self.flush_wrap_buffer()?;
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

/// The attributes a marker in `style` is drawn with while `base` is active.
///
/// The marker keeps the background, so it sits inside a shaded region like the
/// text around it.
/// It takes the foreground and the intensity of `base` where `style` inherits
/// them, and nothing else.
fn marker_state(base: &AnsiState, style: &Style) -> AnsiState {
    let mut state = AnsiState {
        background: base.background.clone(),
        ..AnsiState::default()
    };
    if style.fg == Some(ElementColor::Inherit) {
        state.foreground.clone_from(&base.foreground);
    }
    if style.intensity == Some(Intensity::Inherit) {
        state.bold = base.bold;
        state.dim = base.dim;
    }
    style.apply(&mut state);
    state
}

/// `text` with each escape inserted ahead of the byte at its offset.
///
/// `escapes` must be ordered by offset.
fn splice_escapes(text: &str, escapes: &[(usize, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut written = 0;
    for (offset, code) in escapes {
        out.push_str(&text[written..*offset]);
        out.push_str(code);
        written = *offset;
    }
    out.push_str(&text[written..]);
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
