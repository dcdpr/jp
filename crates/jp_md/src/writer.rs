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
    mem,
};

use jp_term::{
    ansi::{self, AnsiState, RESET, Segment},
    background::{BackgroundFill, DefaultBackground, line_fill},
    osc::{self, HYPERLINK_END},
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

    /// Stack of `(start_offset, background_sgr_param)` pushed for each nested
    /// block prefix, in text order.
    ///
    /// The innermost entry determines the background behind every line's
    /// prefix.
    backgrounds: Vec<(usize, Option<String>)>,
}

impl LinePrefix {
    /// Append `text` to the prefix.
    ///
    /// `style` is applied to the run the way [`TerminalWriter::write_marker`]
    /// applies it.
    /// `background` is the background of the block the run opens, as an SGR
    /// parameter: every line's prefix is drawn on it, so a quote marker on a
    /// wrapped line sits on the quote's background as the first one does.
    pub(crate) fn push(&mut self, text: &str, style: &Style, background: Option<String>) {
        let start = self.text.len();
        if !style.is_empty() && !text.is_empty() {
            self.spans.push(PrefixSpan {
                start,
                end: start + text.len(),
                style: *style,
            });
        }
        self.backgrounds.push((start, background));
        self.text.push_str(text);
    }

    /// Remove the last `size` bytes of the prefix.
    pub(crate) fn pop(&mut self, size: usize) {
        let new_size = self.text.len().saturating_sub(size);
        self.text.truncate(new_size);
        self.spans.retain(|span| span.end <= new_size);
        self.backgrounds.retain(|(start, _)| *start < new_size);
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
    pub(crate) prefix: LinePrefix,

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
            prefix: LinePrefix {
                text: " ".repeat(indent),
                spans: Vec::new(),
                backgrounds: Vec::new(),
            },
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
        self.write_escape(&escape)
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
        self.write_escape(&escape)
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

        // The line the marker opens has to exist before its attributes are
        // recorded, or they land at the end of the line before it.
        self.flush_line_breaks()?;
        self.push_style(&marker_style(style))?;
        self.output(marker, false)?;
        self.pop_style()
    }

    /// Record an ANSI escape at the current position in the wrap buffer.
    ///
    /// The escape is stored in a side-channel and injected into the output at
    /// the correct byte offset when the buffer is flushed or split by the
    /// wrapping logic.
    /// An empty `code` records nothing.
    pub(crate) fn write_escape(&mut self, code: &str) -> fmt::Result {
        if code.is_empty() {
            return Ok(());
        }

        if self.width == 0 {
            self.output.write_str(code)
        } else {
            let offset = self.wrap_buffer.len();
            self.escapes.push((offset, code.to_string()));
            Ok(())
        }
    }

    /// Flush the entire wrap buffer (with escapes) to the output writer.
    ///
    /// Callers are expected to push a trailing `RESET` escape before flushing
    /// when `attrs` is active, so the terminal state is `default` afterwards.
    /// `batch_initial_attrs` is reset accordingly.
    fn flush_wrap_buffer(&mut self) -> fmt::Result {
        let merged = splice_escapes(&self.wrap_buffer, &self.escapes);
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
    ///   (already done by [`splice_escapes`]) and replayed onto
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
    fn wrap_break(&mut self) -> fmt::Result {
        let break_pos = self.last_breakable;
        let rest_start = break_pos + 1;

        // Emit everything up to (and including escapes anchored at) break_pos.
        let first_part = splice_escapes(&self.wrap_buffer[..break_pos], &self.escapes);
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
        // Every line closes its hyperlink, so each batch starts without an
        // active link.
        let mut link_at_break = None;
        let mut late_escapes: Vec<(usize, String)> = Vec::new();
        for (offset, code) in self.escapes.drain(..) {
            if offset <= break_pos {
                // A recorded escape can be a *compound* sequence: the restore
                // pushed after a previous wrap concatenates one escape per
                // active attribute. Scan the whole string rather than parsing
                // it as a single escape, or every attribute in a compound
                // restore is silently dropped from the reconstructed state.
                attrs_at_break.update_from_str(&code);
                link_at_break = osc::hyperlink_after(&code, link_at_break);
            } else {
                let new_offset = self.prefix.text.len() + (offset - rest_start);
                late_escapes.push((new_offset, code));
            }
        }

        if link_at_break.is_some() {
            self.output.write_str(HYPERLINK_END)?;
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
        // line, the prefix on the block's background. Late escapes take it
        // from there.
        let prefix_attrs = prefix_attrs(
            &attrs_at_break,
            &self.prefix,
            self.default_background.as_ref(),
        );
        if prefix_attrs.is_active() {
            self.escapes.push((0, prefix_attrs.restore_sequence()));
        }
        self.escapes.extend(self.prefix.escapes(&prefix_attrs));
        let resume = prefix_attrs.transition_to(&attrs_at_break);
        if !resume.is_empty() {
            self.escapes.push((self.prefix.text.len(), resume));
        }
        if let Some(start) = link_at_break {
            self.escapes.push((self.prefix.text.len(), start));
        }

        self.wrap_buffer.push_str(&self.prefix.text);
        self.wrap_buffer.push_str(&rest);
        self.escapes.extend(late_escapes);

        // The terminal is in default state now (either RESET was emitted, or
        // attrs_at_break was already inactive). The new batch's escapes
        // bring it back up to `attrs`.
        self.batch_initial_attrs = AnsiState::default();

        // `rest` carries no prefix of its own, so it advances from the column
        // the freshly written prefix leaves the cursor at.
        self.column = ansi::advance_column(self.prefix.width(), &rest);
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
        if let Some(escape) = self.link.escape_before(last_was_cr) {
            self.write_escape(&escape)?;
        }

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

    /// Open a line with the prefix, leaving the column just past it.
    ///
    /// The attributes the last line break closed are re-opened first, so
    /// visible prefix characters (a blockquote's `>`) are drawn in them.
    fn open_line(&mut self) -> fmt::Result {
        if self.pending_attr_restore {
            self.pending_attr_restore = false;
            if self.attrs.is_active() {
                let seq = self.attrs.restore_sequence();
                self.write_escape(&seq)?;
            }
        }

        self.write_prefix()?;
        self.column = self.prefix.width();
        Ok(())
    }

    /// Write the accumulated prefix (blockquote `> `, list indent, etc.).
    ///
    /// The prefix is drawn on the block's background, so an inline element that
    /// opens the line, such as inline code, does not shade it.
    fn write_prefix(&mut self) -> fmt::Result {
        if self.prefix.text.is_empty() {
            return Ok(());
        }

        // `open_line` re-opens `attrs` before the prefix, so that is the state
        // the prefix departs from and returns to.
        let base = prefix_attrs(&self.attrs, &self.prefix, self.default_background.as_ref());
        let mut escapes = vec![(0, self.attrs.transition_to(&base))];
        escapes.extend(self.prefix.escapes(&base));
        escapes.push((self.prefix.text.len(), base.transition_to(&self.attrs)));
        escapes.retain(|(_, code)| !code.is_empty());

        if self.width == 0 {
            self.output
                .write_str(&splice_escapes(&self.prefix.text, &escapes))?;
        } else {
            let start = self.wrap_buffer.len();
            self.escapes.extend(
                escapes
                    .into_iter()
                    .map(|(offset, code)| (start + offset, code)),
            );
            self.wrap_buffer.push_str(&self.prefix.text);
        }
        self.window.clear();
        let prefix_bytes = self.prefix.text.as_bytes();
        let start = prefix_bytes.len().saturating_sub(2);
        self.window.extend_from_slice(&prefix_bytes[start..]);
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
                self.open_line()?;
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

    /// Emit any pending line breaks queued since the last write.
    ///
    /// [`output`] flushes line breaks automatically; call this directly before
    /// modifying attributes so the attribute change lands on the new line
    /// rather than the previous one.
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
            let more_follow = self.need_cr > 1;
            self.need_cr -= 1;

            // Nothing was written yet, so there is no line to end.
            if self.window.is_empty() {
                continue;
            }

            // A line break the output already ends with counts as one of the
            // requested ones. The blank line after it still takes the prefix.
            if last_crs_consume > 0 {
                last_crs_consume -= 1;
                if more_follow {
                    self.open_line()?;
                }
                continue;
            }

            self.write_visible("\n")?;

            // The line just opened stays blank, and still takes the prefix: the
            // bar of a blockquote runs through the gap between its paragraphs.
            if more_follow {
                self.open_line()?;
            }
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

        let default_background = self.default_background.as_ref();
        let body = match shading {
            Some(background) => shaded_block(
                s,
                background,
                &self.prefix,
                &prefix_attrs(&self.attrs, &self.prefix, default_background),
            ),
            None => indented_block(s, self.prefix.width(), default_background),
        };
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
        debug_assert!(
            self.link.start.is_none(),
            "every hyperlink needs to be ended"
        );
        let end = self.link.set(None);
        self.write_escape(end)?;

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

/// Compute the [`AnsiState`] for drawing `prefix` on a line where `attrs` is
/// active.
///
/// Uses the innermost block background recorded on `prefix` (or
/// `default_background` if none), ignoring inline backgrounds such as inline
/// code.
fn prefix_attrs(
    attrs: &AnsiState,
    prefix: &LinePrefix,
    default_background: Option<&DefaultBackground>,
) -> AnsiState {
    let background = prefix.backgrounds.last().map_or_else(
        || default_background.map(DefaultBackground::param),
        |(_, background)| background.clone(),
    );

    AnsiState {
        background,
        ..attrs.clone()
    }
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
