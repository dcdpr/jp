//! ANSI SGR escape constants, state tracking, and escape-aware measurement.
//!
//! [`segments`] is the tokenizer everything else here is built on: it splits a
//! byte stream into visible text and complete escape sequences.
//! [`AnsiState`] tracks which attributes a stream has left active, so a writer
//! can close them at a line break and re-open them on the next line.
//! [`visual_width`] measures how many columns text occupies, skipping escapes.
//! [`advance_column`] answers a different question: where the cursor ends up,
//! which a tab or a carriage return moves somewhere the column count does not
//! predict.
//! `"a\tb"` occupies 3 columns and leaves the cursor at 9, so padding to a
//! fixed column has to go through `advance_column`.

use unicode_width::UnicodeWidthStr as _;

/// Columns between tab stops.
///
/// Terminals, and hosts that lay out their own output area, advance a tab to
/// the next multiple of this.
pub const TAB_STOP: usize = 8;

/// SGR: Bold on.
pub const BOLD_START: &str = "\x1b[1m";

/// SGR: Bold and dim off.
///
/// Bold and dim share SGR 22, so disabling one while the other stays active
/// requires re-enabling the remaining attribute.
pub const BOLD_END: &str = "\x1b[22m";

/// SGR: Dim on.
pub const DIM_START: &str = "\x1b[2m";

/// SGR: Italic on.
pub const ITALIC_START: &str = "\x1b[3m";

/// SGR: Italic off.
pub const ITALIC_END: &str = "\x1b[23m";

/// SGR: Underline on.
pub const UNDERLINE_START: &str = "\x1b[4m";

/// SGR: Underline off.
pub const UNDERLINE_END: &str = "\x1b[24m";

/// SGR: Strikethrough on.
pub const STRIKETHROUGH_START: &str = "\x1b[9m";

/// SGR: Strikethrough off.
pub const STRIKETHROUGH_END: &str = "\x1b[29m";

/// SGR: Background color reset.
pub const BG_END: &str = "\x1b[49m";

/// SGR: Foreground color reset.
pub const FG_END: &str = "\x1b[39m";

/// SGR: Full attribute reset.
pub const RESET: &str = "\x1b[0m";

/// Tracks which ANSI SGR attributes are currently active.
///
/// Feed it every escape a stream emits, and it answers what a line break has to
/// close and what the next line has to re-open.
/// Attributes combined into one escape are tracked individually, so
/// `\x1b[1;48;5;236m` registers as both bold and a background.
#[derive(Debug, Clone, Default)]
#[expect(clippy::struct_excessive_bools)]
pub struct AnsiState {
    /// Bold text (SGR 1 / 22).
    pub bold: bool,

    /// Dim text (SGR 2 / 22).
    pub dim: bool,

    /// Italic text (SGR 3 / 23).
    pub italic: bool,

    /// Underlined text (SGR 4 / 24).
    pub underline: bool,

    /// Strikethrough text (SGR 9 / 29).
    pub strikethrough: bool,

    /// Active foreground color escape param, e.g. `"38;5;248"`.
    ///
    /// Stored as the bare parameter (without `\x1b[` prefix and `m` suffix) so
    /// the restore sequence can re-emit it generically.
    pub foreground: Option<String>,

    /// Active background color escape param, e.g. `"48;5;248"`.
    ///
    /// Stored as the bare parameter (without `\x1b[` prefix and `m` suffix) so
    /// the restore sequence can re-emit it generically.
    pub background: Option<String>,
}

impl AnsiState {
    /// Returns `true` if any attribute is currently active.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.bold
            || self.dim
            || self.italic
            || self.underline
            || self.strikethrough
            || self.foreground.is_some()
            || self.background.is_some()
    }

    /// Update the tracked state from a complete ANSI SGR escape (e.g.
    /// `"\x1b[1m"` or the compound `"\x1b[1;48;5;236m"`).
    ///
    /// Each `;`-separated SGR sub-parameter is parsed, so attributes combined
    /// into one escape (`\x1b[1;48;5;236m`, `\x1b[0;48;5;236m`, `\x1b[39;49m`)
    /// are all tracked — matching only the leading sub-parameter would miss
    /// every attribute after the first.
    /// Non-SGR escapes (anything not of the form `\x1b[…m`) leave the state
    /// untouched.
    ///
    /// Returns `true` when the escape resets all attributes or sets/clears the
    /// background — the signal a default-background overlay uses to know it
    /// must re-assert its fill after the escape is forwarded.
    pub fn update(&mut self, esc: &str) -> bool {
        let Some(params) = esc.strip_prefix("\x1b[").and_then(|s| s.strip_suffix('m')) else {
            return false;
        };

        // An empty parameter list (`\x1b[m`) is shorthand for a full reset.
        if params.is_empty() {
            *self = Self::default();
            return true;
        }

        let mut touched_background = false;
        let mut tokens = params.split(';');
        while let Some(code) = tokens.next() {
            match code {
                "0" => {
                    *self = Self::default();
                    touched_background = true;
                }
                "1" => self.bold = true,
                "2" => self.dim = true,
                "22" => {
                    self.bold = false;
                    self.dim = false;
                }
                "3" => self.italic = true,
                "23" => self.italic = false,
                "4" => self.underline = true,
                "24" => self.underline = false,
                "9" => self.strikethrough = true,
                "29" => self.strikethrough = false,
                "39" => self.foreground = None,
                "49" => {
                    self.background = None;
                    touched_background = true;
                }
                "38" => {
                    if let Some(color) = consume_color("38", &mut tokens) {
                        self.foreground = Some(color);
                    }
                }
                "48" => {
                    if let Some(color) = consume_color("48", &mut tokens) {
                        self.background = Some(color);
                    }
                    touched_background = true;
                }
                // Simple (40–47) and bright (100–107) background codes — the
                // form crossterm's named-color helpers (`on_red()`, …) emit.
                "40" | "41" | "42" | "43" | "44" | "45" | "46" | "47" | "100" | "101" | "102"
                | "103" | "104" | "105" | "106" | "107" => {
                    self.background = Some(code.to_string());
                    touched_background = true;
                }
                // Simple (30–37) and bright (90–97) foreground codes.
                "30" | "31" | "32" | "33" | "34" | "35" | "36" | "37" | "90" | "91" | "92"
                | "93" | "94" | "95" | "96" | "97" => {
                    self.foreground = Some(code.to_string());
                }
                _ => {}
            }
        }

        touched_background
    }

    /// Update state by scanning all ANSI escape sequences in `s`.
    pub fn update_from_str(&mut self, s: &str) {
        for segment in segments(s) {
            if let Segment::Escape(esc) = segment {
                let _affects_background = self.update(esc);
            }
        }
    }

    /// Builds a string that re-activates all currently active attributes.
    #[must_use]
    pub fn restore_sequence(&self) -> String {
        let mut s = String::new();
        if self.bold {
            s.push_str(BOLD_START);
        }
        if self.dim {
            s.push_str(DIM_START);
        }
        if self.italic {
            s.push_str(ITALIC_START);
        }
        if self.underline {
            s.push_str(UNDERLINE_START);
        }
        if self.strikethrough {
            s.push_str(STRIKETHROUGH_START);
        }
        if let Some(fg) = &self.foreground {
            s.push_str("\x1b[");
            s.push_str(fg);
            s.push('m');
        }
        if let Some(bg) = &self.background {
            s.push_str("\x1b[");
            s.push_str(bg);
            s.push('m');
        }
        s
    }

    /// Build the SGR escape sequences that transition from `self` to `next`.
    ///
    /// Emits only attributes that differ, each as its own escape sequence, in
    /// the order intensity, italic, underline, strikethrough, foreground, and
    /// background.
    /// Returns an empty string when the two states are equal.
    #[must_use]
    pub fn transition_to(&self, next: &Self) -> String {
        let mut s = String::new();

        // SGR 22 disables both bold and dim, so after it neither is active and
        // whichever `next` keeps is enabled again.
        let closes_intensity = (self.bold && !next.bold) || (self.dim && !next.dim);
        let (bold, dim) = if closes_intensity {
            s.push_str(BOLD_END);
            (false, false)
        } else {
            (self.bold, self.dim)
        };
        push_toggle(&mut s, bold, next.bold, BOLD_START, BOLD_END);
        push_toggle(&mut s, dim, next.dim, DIM_START, BOLD_END);

        push_toggle(&mut s, self.italic, next.italic, ITALIC_START, ITALIC_END);
        push_toggle(
            &mut s,
            self.underline,
            next.underline,
            UNDERLINE_START,
            UNDERLINE_END,
        );
        push_toggle(
            &mut s,
            self.strikethrough,
            next.strikethrough,
            STRIKETHROUGH_START,
            STRIKETHROUGH_END,
        );
        push_color(
            &mut s,
            self.foreground.as_deref(),
            next.foreground.as_deref(),
            FG_END,
        );
        push_color(
            &mut s,
            self.background.as_deref(),
            next.background.as_deref(),
            BG_END,
        );

        s
    }
}

/// Append the escape that switches a boolean attribute from `from` to `to`.
fn push_toggle(out: &mut String, from: bool, to: bool, start: &str, end: &str) {
    if from == to {
        return;
    }
    out.push_str(if to { start } else { end });
}

/// Append the escape that switches a color channel from `from` to `to`, where
/// both are bare SGR parameters and `reset` returns the channel to the
/// terminal's default.
fn push_color(out: &mut String, from: Option<&str>, to: Option<&str>, reset: &str) {
    if from == to {
        return;
    }
    match to {
        Some(param) => {
            out.push_str("\x1b[");
            out.push_str(param);
            out.push('m');
        }
        None => out.push_str(reset),
    }
}

/// Read the operands of a `38` (foreground) or `48` (background) SGR color
/// introducer, returning the full parameter string (e.g. `"48;5;236"` or
/// `"48;2;80;73;69"`).
///
/// `38`/`48` are followed by either `5;<index>` (8-bit) or `2;<r>;<g>;<b>`
/// (24-bit); those operands are consumed from `tokens` so the surrounding
/// parser resumes at the next attribute.
/// Returns `None` for a malformed introducer, having consumed whatever operands
/// it did read.
fn consume_color<'a, I: Iterator<Item = &'a str>>(prefix: &str, tokens: &mut I) -> Option<String> {
    match tokens.next()? {
        "5" => {
            let index = tokens.next()?;
            Some(format!("{prefix};5;{index}"))
        }
        "2" => {
            let r = tokens.next()?;
            let g = tokens.next()?;
            let b = tokens.next()?;
            Some(format!("{prefix};2;{r};{g};{b}"))
        }
        _ => None,
    }
}

/// Whether `esc` is an SGR sequence (`\x1b[…m`).
///
/// SGR is the only family [`AnsiState`] tracks, so this doubles as the test for
/// whether an escape's effect can be closed with [`RESET`] or re-opened after a
/// line break.
#[must_use]
pub fn is_sgr(esc: &str) -> bool {
    esc.starts_with("\x1b[") && esc.ends_with('m')
}

/// A lexical segment of a string that may contain ANSI escape sequences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment<'a> {
    /// A run of visible characters (no escape bytes).
    Text(&'a str),

    /// A complete ANSI escape sequence, including the leading `\x1b`.
    /// An unterminated trailing escape is yielded as-is.
    Escape(&'a str),
}

/// Split `s` into visible-text runs and ANSI escape sequences.
///
/// An escape sequence runs from `\x1b` through the first ASCII letter or `~` —
/// sufficient for the SGR/CSI sequences JP emits and consumes.
/// This is the single tokenizer every escape-aware routine goes through, so the
/// termination rule cannot drift between call sites.
#[must_use]
pub const fn segments(s: &str) -> Segments<'_> {
    Segments { rest: s }
}

/// Iterator returned by [`segments`].
pub struct Segments<'a> {
    /// Remaining unscanned input.
    rest: &'a str,
}

impl<'a> Iterator for Segments<'a> {
    type Item = Segment<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }

        if let Some(after_esc) = self.rest.strip_prefix('\x1b') {
            // OSC string sequences (`\x1b]…`) run to their BEL/ST terminator,
            // not the first letter — so an OSC 8 hyperlink stays a single escape
            // instead of being split across the URL.
            if let Some(body) = after_esc.strip_prefix(']') {
                let end = osc_terminator_end(body).map_or(self.rest.len(), |term| 2 + term);
                let (escape, rest) = self.rest.split_at(end);
                self.rest = rest;
                return Some(Segment::Escape(escape));
            }

            let end = after_esc
                .char_indices()
                .find(|&(_, c)| c.is_ascii_alphabetic() || c == '~')
                .map_or(self.rest.len(), |(idx, c)| 1 + idx + c.len_utf8());
            let (escape, rest) = self.rest.split_at(end);
            self.rest = rest;
            return Some(Segment::Escape(escape));
        }

        let end = self.rest.find('\x1b').unwrap_or(self.rest.len());
        let (text, rest) = self.rest.split_at(end);
        self.rest = rest;
        Some(Segment::Text(text))
    }
}

/// Find the end (exclusive byte offset) of an OSC string terminator within an
/// OSC body — the bytes following `\x1b]`.
///
/// OSC sequences end with either BEL (`\x07`) or ST (`\x1b\\`).
/// Returns `None` when the body holds no terminator yet (an OSC split across a
/// write boundary), so the caller treats the remainder as one unterminated
/// escape.
fn osc_terminator_end(body: &str) -> Option<usize> {
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            0x07 => return Some(i + 1),
            0x1b if bytes.get(i + 1) == Some(&b'\\') => return Some(i + 2),
            _ => i += 1,
        }
    }
    None
}

/// The visible text of `s`, with every ANSI escape sequence removed.
///
/// Joining the text runs (found via the shared [`segments`] scanner) into one
/// string is what lets multi-codepoint sequences (emoji presentation via VS16,
/// ZWJ sequences, script-specific ligatures) measure correctly even when an
/// escape sits between a base character and its combining mark.
/// Grapheme cluster boundaries are a property of this text, not of the escape
/// separated runs it was built from, so anything measuring or cutting on
/// cluster boundaries has to work from here.
#[must_use]
pub fn visible_text(s: &str) -> String {
    let mut plain = String::new();
    for segment in segments(s) {
        if let Segment::Text(text) = segment {
            plain.push_str(text);
        }
    }
    plain
}

/// Calculate the visual width of a string, ignoring ANSI escape sequences.
///
/// A tab counts as a single column.
/// Use [`advance_column`] where the resulting cursor position matters, since a
/// tab moves the cursor to the next tab stop instead.
#[must_use]
pub fn visual_width(s: &str) -> usize {
    visible_text(s).width()
}

/// The column the cursor sits at after writing `s` from `column`.
///
/// ANSI escape sequences contribute nothing, a tab moves to the next multiple
/// of [`TAB_STOP`], and a carriage return returns to column 0 — the positions
/// the display actually arrives at, so text padded to a fixed column lands
/// there instead of overshooting.
#[must_use]
pub fn advance_column(column: usize, s: &str) -> usize {
    let plain = visible_text(s);
    let mut column = column;
    let mut start = 0;
    for (index, byte) in plain.bytes().enumerate() {
        match byte {
            b'\t' => {
                column += plain[start..index].width();
                column = (column / TAB_STOP + 1) * TAB_STOP;
                start = index + 1;
            }
            // Everything written before the return is overwritten, so its width
            // drops out of the calculation entirely.
            b'\r' => {
                column = 0;
                start = index + 1;
            }
            _ => {}
        }
    }
    column + plain[start..].width()
}

#[cfg(test)]
#[path = "ansi_tests.rs"]
mod tests;
