//! Positions in one version of a file, and how they carry to another version.
//!
//! Lines are counted as `md_html::Lines` counts them: a line ends at `\n`,
//! `\r\n`, or a `\r` not followed by `\n`, and text that ends in a line ending
//! has an empty last line after it.
//! Columns count Unicode code points from 1.
//!
//! A [`Range`] identifies the portion of a file a comment targets, and [`Text`]
//! extracts it from one version of the file.
//! Every diff in this module compares lines via [`comparison_key`]: on a table
//! row (a line whose trimmed content starts and ends with `|`), runs of
//! whitespace between words collapse to a single space, so re-padding a
//! Markdown table's columns does not mark unchanged rows as modified.
//! Every other line, along with a row's leading and trailing whitespace, is
//! compared verbatim so spacing edits in code remain visible.
//!
//! [`LineMap`] projects a range from one version to another across a line diff:
//! the range moves with its lines when every covered line is unchanged
//! (ignoring line-ending conversions) and contiguous; otherwise it does not
//! project.
//! A column on a table row whose internal spacing changed maps to the same
//! character of the same word ([`carry_column`]).
//! A range that does not project still has a [`LineMap::successor`]: the lines
//! the diff places where the original lines stood.
//! Nothing here matches text fuzzily.

use std::{borrow::Cow, fmt, ops, str::FromStr};

use md_html::{LineColumn, Lines};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use similar::{
    Algorithm, DiffOp, TextDiff, capture_diff_slices, group_diff_ops, udiff::UnifiedDiffHunk,
};

/// The diff algorithm behind both [`LineMap`] and [`hunks`].
const ALGORITHM: Algorithm = Algorithm::Myers;

/// Unchanged lines a unified diff shows around each change.
const CONTEXT_LINES: usize = 3;

/// The part of a file a comment is about.
///
/// Written `42` or `42-45` for whole lines, and `42:5-43:18` for the text from
/// line 42, column 5, up to but not including line 43, column 18.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Range {
    /// Lines `first` through `last`, without the last one's line ending.
    Lines { first: usize, last: usize },

    /// From `start` up to but not including `end`.
    Span { start: LineColumn, end: LineColumn },
}

impl Range {
    /// The first and last line whose text the range covers.
    ///
    /// A span that ends at the start of a later line covers nothing of that
    /// line, only the line ending before it.
    fn covered(self) -> (usize, usize) {
        match self {
            Self::Lines { first, last } => (first, last),
            Self::Span { start, end } if end.column == 1 && end.line > start.line => {
                (start.line, end.line - 1)
            }
            Self::Span { start, end } => (start.line, end.line),
        }
    }

    /// The same range with line `from` moved to line `to`, and every other line
    /// moved with it.
    ///
    /// Every line of the range is at or below `from`.
    fn moved(self, from: usize, to: usize) -> Self {
        let line = |line: usize| line - from + to;

        match self {
            Self::Lines { first, last } => Self::Lines {
                first: line(first),
                last: line(last),
            },
            Self::Span { start, end } => Self::Span {
                start: LineColumn {
                    line: line(start.line),
                    column: start.column,
                },
                end: LineColumn {
                    line: line(end.line),
                    column: end.column,
                },
            },
        }
    }

    /// The last line whose text the range covers.
    pub fn last_line(self) -> usize {
        self.covered().1
    }

    fn runs_backwards(self) -> bool {
        match self {
            Self::Lines { first, last } => first > last,
            Self::Span { start, end } => start > end,
        }
    }
}

impl fmt::Display for Range {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lines { first, last } if first == last => write!(f, "{first}"),
            Self::Lines { first, last } => write!(f, "{first}-{last}"),
            Self::Span { start, end } => write!(
                f,
                "{}:{}-{}:{}",
                start.line, start.column, end.line, end.column
            ),
        }
    }
}

impl FromStr for Range {
    type Err = String;

    /// Read `42`, `42-45`, or `42:5-43:18`.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (from, to) = match text.split_once('-') {
            Some((from, to)) => (from, Some(to)),
            None => (text, None),
        };

        let range = match (position(from), to.map(position)) {
            (Some(Position::Line(line)), None) => Self::Lines {
                first: line,
                last: line,
            },
            (Some(Position::Line(first)), Some(Some(Position::Line(last)))) => {
                Self::Lines { first, last }
            }
            (Some(Position::At(start)), Some(Some(Position::At(end)))) => Self::Span { start, end },
            _ => {
                return Err(format!(
                    "`{text}` is not a range; give a line, `42`, lines, `42-45`, or a span from a \
                     line and column to another, `42:5-43:18`."
                ));
            }
        };

        if range.runs_backwards() {
            return Err(format!("The range `{text}` ends before it starts."));
        }

        Ok(range)
    }
}

impl Serialize for Range {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Range {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(de::Error::custom)
    }
}

/// One end of a range as written: a line, or a line and a column.
enum Position {
    Line(usize),
    At(LineColumn),
}

fn position(text: &str) -> Option<Position> {
    match text.split_once(':') {
        None => number(text).map(Position::Line),
        Some((line, column)) => Some(Position::At(LineColumn {
            line: number(line)?,
            column: number(column)?,
        })),
    }
}

/// A number from 1 up, written in ASCII digits alone.
fn number(text: &str) -> Option<usize> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }

    text.parse().ok().filter(|number| *number > 0)
}

/// One version of a file, indexed by line.
pub struct Text<'a> {
    text: &'a str,
    lines: Lines<'a>,
}

impl<'a> Text<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            lines: Lines::new(text),
        }
    }

    /// Each line, with its line ending.
    ///
    /// The last line has none, and is empty when the text ends in a line
    /// ending.
    pub fn lines(&self) -> Vec<&'a str> {
        let mut lines = vec![];
        let mut number = 1;
        while let Some(line) = self.lines.line_range(number) {
            let end = self
                .lines
                .line_range(number + 1)
                .map_or(self.text.len(), |next| next.start);
            lines.extend(self.text.get(line.start..end));
            number += 1;
        }

        lines
    }

    /// Each line without its line ending; the last is empty when the text ends
    /// in a line ending.
    pub fn contents(&self) -> Vec<&'a str> {
        (1..)
            .map_while(|number| self.lines.line_range(number))
            .filter_map(|range| self.text.get(range))
            .collect()
    }

    /// The bytes `range` covers, or `None` when it reaches outside the text.
    pub fn bytes(&self, range: Range) -> Option<ops::Range<usize>> {
        let (start, end) = match range {
            Range::Lines { first, last } => (
                self.lines.line_range(first)?.start,
                self.lines.line_range(last)?.end,
            ),
            Range::Span { start, end } => (self.lines.offset(start)?, self.lines.offset(end)?),
        };

        (start <= end).then_some(start..end)
    }

    /// The text `range` covers, or `None` when it reaches outside the text.
    pub fn excerpt(&self, range: Range) -> Option<&'a str> {
        self.text.get(self.bytes(range)?)
    }

    /// Return the byte offset where 1-based `line` starts, or `self.text.len()`
    /// if `line` is past the end of the text.
    pub fn line_start(&self, line: usize) -> usize {
        self.lines
            .line_range(line)
            .map_or(self.text.len(), |range| range.start)
    }

    /// The span covering `bytes`, UTF-8 byte offsets with the end exclusive.
    ///
    /// `None` when an offset lies outside the text or inside a character, or
    /// the range ends before it starts.
    pub fn span_of(&self, bytes: ops::Range<usize>) -> Option<Range> {
        if bytes.start > bytes.end {
            return None;
        }

        Some(Range::Span {
            start: self.lines.line_column(bytes.start)?,
            end: self.lines.line_column(bytes.end)?,
        })
    }

    /// Return each line with its line ending, omitting the trailing empty
    /// segment after a final newline.
    pub fn shown(&self) -> Vec<&'a str> {
        let mut lines = self.lines();
        if lines.last().is_some_and(|line| line.is_empty()) {
            lines.pop();
        }

        lines
    }

    /// Narrow `lines` to the one place in them that holds `quote`.
    ///
    /// Refused when `lines` reach outside the text, or `quote` is empty or
    /// occurs in them other than once, overlapping occurrences included.
    pub fn narrow(&self, lines: Range, quote: &str) -> Result<Range, String> {
        if quote.is_empty() {
            return Err("`quote` is empty.".to_owned());
        }
        let bytes = self
            .bytes(lines)
            .ok_or_else(|| format!("Lines {lines} lie outside the file."))?;
        let within = self.text.get(bytes.clone()).unwrap_or_default();

        let start = match occurrences(within, quote).as_slice() {
            [] => return Err(format!("`quote` doesn't occur in lines {lines}.")),
            [only] => bytes.start + only,
            many => {
                return Err(format!(
                    "`quote` occurs {} times in lines {lines}; quote more of the line to name one \
                     of them.",
                    many.len()
                ));
            }
        };
        let position = |offset| self.lines.line_column(offset);

        match (position(start), position(start + quote.len())) {
            (Some(start), Some(end)) => Ok(Range::Span { start, end }),
            _ => Err(format!("`quote` doesn't occur in lines {lines}.")),
        }
    }
}

/// Where `needle` starts in `haystack`, each time it occurs, overlapping
/// occurrences included; `needle` is not empty.
fn occurrences(haystack: &str, needle: &str) -> Vec<usize> {
    let step = needle.chars().next().map_or(1, char::len_utf8);
    let mut found = vec![];
    let mut from = 0;
    while let Some(index) = haystack.get(from..).and_then(|rest| rest.find(needle)) {
        found.push(from + index);
        from += index + step;
    }

    found
}

/// Return the normalized key used to compare `line` in line diffs.
///
/// For a Markdown table row (whose trimmed body starts and ends with `|`),
/// collapses runs of whitespace between words to a single space while
/// preserving leading indentation, trailing whitespace, and the line ending.
/// Returns all other lines unchanged.
///
/// Only table rows are normalized because Markdown formatters re-pad every row
/// when a column width changes, whereas spacing changes elsewhere (especially
/// in code) are meaningful edits.
/// Trailing whitespace is preserved because two trailing spaces encode a
/// Markdown hard line break.
fn comparison_key(line: &str) -> Cow<'_, str> {
    let (body, ending) = split_ending(line);
    let start = body.len() - body.trim_start().len();
    let end = body.trim_end().len();
    if start >= end {
        return Cow::Borrowed(line);
    }
    let middle = &body[start..end];
    let row = middle.len() >= 2 && middle.starts_with('|') && middle.ends_with('|');
    let spaced = middle.contains("  ") || middle.contains(|c: char| c.is_whitespace() && c != ' ');
    if !row || !spaced {
        return Cow::Borrowed(line);
    }

    let mut out = String::with_capacity(line.len());
    out.push_str(&body[..start]);
    for (index, word) in middle.split_whitespace().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        out.push_str(word);
    }
    out.push_str(&body[end..]);
    out.push_str(ending);

    Cow::Owned(out)
}

/// Split `line` into its body and trailing line ending (`""` if none).
fn split_ending(line: &str) -> (&str, &str) {
    let body = line
        .strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .or_else(|| line.strip_suffix('\r'))
        .unwrap_or(line);

    line.split_at(body.len())
}

fn comparison_keys<'a>(lines: &[&'a str]) -> Vec<Cow<'a, str>> {
    lines.iter().map(|line| comparison_key(line)).collect()
}

/// Compute the line diff operations from `old` to `new`, comparing lines by
/// [`comparison_key`].
fn line_ops(old: &[&str], new: &[&str]) -> Vec<DiffOp> {
    capture_diff_slices(ALGORITHM, &comparison_keys(old), &comparison_keys(new))
}

/// Map 1-based `column` from `old` to the corresponding 1-based column in `new`
/// for two lines that compare equal under [`comparison_key`].
///
/// A column inside a word maps to the same character of that word; a column
/// inside a whitespace run maps to the same offset within the corresponding
/// run, clamped to the start of the following word.
fn carry_column(old: &str, new: &str, column: usize) -> usize {
    if old == new {
        return column;
    }
    // Columns count code points from 1.
    let target = column.saturating_sub(1);
    let (mut before_old, mut before_new) = (0, 0);
    for (old_run, new_run) in runs(old).into_iter().zip(runs(new)) {
        if target < before_old + old_run {
            return before_new + (target - before_old).min(new_run) + 1;
        }
        before_old += old_run;
        before_new += new_run;
    }

    before_new + (target - before_old) + 1
}

/// Return the code-point counts of alternating whitespace and non-whitespace
/// runs in `line`.
fn runs(line: &str) -> Vec<usize> {
    let mut runs: Vec<usize> = vec![];
    let mut last = None;
    for c in line.chars() {
        let space = c.is_whitespace();
        match runs.last_mut() {
            Some(count) if last == Some(space) => *count += 1,
            _ => runs.push(1),
        }
        last = Some(space);
    }

    runs
}

/// How the lines of one version of a file map onto another's.
pub struct LineMap<'a> {
    ops: Vec<DiffOp>,
    old: Vec<&'a str>,
    new: Vec<&'a str>,
}

impl<'a> LineMap<'a> {
    /// Diff `old` against `new` by line, without their line endings: a file
    /// converted between `\r\n` and `\n` keeps every line, and the columns a
    /// range counts within one.
    pub fn new(old: &Text<'a>, new: &Text<'a>) -> Self {
        let (old, new) = (old.contents(), new.contents());

        Self {
            ops: line_ops(&old, &new),
            old,
            new,
        }
    }

    /// Where `range` in the old version falls in the new one.
    ///
    /// `None` when a line the range covers changed, or when the lines it covers
    /// are no longer adjacent.
    /// A line whose only change is its spacing between words is unchanged, and
    /// a column on it carries to the same text.
    pub fn project(&self, range: Range) -> Option<Range> {
        let (first, last) = range.covered();
        let to = self.ops.iter().find_map(|op| kept(op, first, last))?;
        let moved = range.moved(first, to);

        let (
            Range::Span {
                start: from,
                end: until,
            },
            Range::Span { start, end },
        ) = (range, moved)
        else {
            return Some(moved);
        };

        Some(Range::Span {
            start: self.carried(from, start, last)?,
            end: self.carried(until, end, last)?,
        })
    }

    /// Map `from` (a position in the old version) to `moved` (its shifted line
    /// in the new version) with its column adjusted for inter-word whitespace
    /// changes.
    ///
    /// If `from.line > last` (a span endpoint at column 1 of the line following
    /// the last covered line), the column is unchanged.
    fn carried(&self, from: LineColumn, moved: LineColumn, last: usize) -> Option<LineColumn> {
        if from.line > last {
            return Some(moved);
        }
        let old = self.old.get(from.line.checked_sub(1)?)?;
        let new = self.new.get(moved.line.checked_sub(1)?)?;

        Some(LineColumn {
            line: moved.line,
            column: carry_column(old, new, from.column),
        })
    }

    /// Return the lines in the new version that stand where `range` in the old
    /// version stood, derived from the line diff.
    ///
    /// Includes unchanged lines at their new positions, replacement lines, and
    /// lines inserted strictly between two lines of `range`, but excludes lines
    /// inserted before or after `range`.
    /// Returns [`Successor::Removed`] when all lines in `range` were deleted
    /// with no replacement.
    pub fn successor(&self, range: Range) -> Successor {
        // `DiffOp` counts lines from 0, and a range from 1.
        let (first, last) = range.covered();
        let (start, end) = (first.saturating_sub(1), last.saturating_sub(1));
        let mut lines: Option<(usize, usize)> = None;
        let mut removed_at = None;
        let mut take = |from: usize, to: usize| {
            lines = Some(lines.map_or((from, to), |(a, b)| (a.min(from), b.max(to))));
        };

        for op in &self.ops {
            let (old, new) = (op.old_range(), op.new_range());
            let overlaps = old.start <= end && old.end > start;
            match *op {
                DiffOp::Equal { .. } if overlaps => {
                    let from = old.start.max(start);
                    let to = (old.end - 1).min(end);
                    take(new.start + (from - old.start), new.start + (to - old.start));
                }
                DiffOp::Replace { .. } if overlaps && !new.is_empty() => {
                    take(new.start, new.end - 1);
                }
                DiffOp::Insert { .. } if old.start > start && old.start <= end => {
                    take(new.start, new.end - 1);
                }
                DiffOp::Delete { .. } | DiffOp::Replace { .. } if overlaps => {
                    removed_at.get_or_insert(new.start);
                }
                _ => {}
            }
        }

        match lines {
            Some((from, to)) => Successor::Lines(Range::Lines {
                first: from + 1,
                last: to + 1,
            }),
            None => Successor::Removed {
                before: removed_at.unwrap_or_default() + 1,
            },
        }
    }

    /// Return the lines in the old version corresponding to [`successor`]: the
    /// lines covered by `range`, widened to include every overlapping modified
    /// or deleted hunk.
    ///
    /// Together, `predecessor` and `successor` represent matching old/new sides
    /// of the same change for line-by-line diffing.
    ///
    /// [`successor`]: Self::successor
    pub fn predecessor(&self, range: Range) -> Range {
        let (first, last) = range.covered();
        let (mut start, mut end) = (first.saturating_sub(1), last.saturating_sub(1));
        for op in &self.ops {
            let old = op.old_range();
            let changed = matches!(op, DiffOp::Replace { .. } | DiffOp::Delete { .. });
            if changed && old.start <= end && old.end > start {
                start = start.min(old.start);
                end = end.max(old.end - 1);
            }
        }

        Range::Lines {
            first: start + 1,
            last: end + 1,
        }
    }

    /// How many lines of the new version the first `count` lines of the old one
    /// became: the line of the new version that the old version's line `count`
    /// ends on, or 0 when nothing of those lines is left.
    ///
    /// Lines replaced keep their place, as far as the lines replacing them
    /// reach, and lines added right after line `count` are not counted.
    pub fn through(&self, count: usize) -> usize {
        let mut reached = 0;
        for op in &self.ops {
            let (old, new) = (op.old_range(), op.new_range());
            if count <= old.start {
                return new.start;
            }
            if count < old.end {
                return new.start + (count - old.start).min(new.len());
            }
            reached = new.end;
        }

        reached
    }
}

/// Lines or deletion point in a new version corresponding to an old version's
/// range ([`LineMap::successor`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Successor {
    /// Whole lines in the new version standing in place of the old range.
    Lines(Range),

    /// All lines in the old range were deleted; `before` is the 1-based line in
    /// the new version immediately following the deletion point.
    Removed { before: usize },
}

/// The line `first` lands on when `op` keeps lines `first` through `last`
/// unchanged and together.
fn kept(op: &DiffOp, first: usize, last: usize) -> Option<usize> {
    let DiffOp::Equal {
        old_index,
        new_index,
        len,
    } = *op
    else {
        return None;
    };

    // `DiffOp` counts lines from 0.
    let (start, end) = (first.checked_sub(1)?, last.checked_sub(1)?);
    if start < old_index || end >= old_index + len {
        return None;
    }

    Some(new_index + (start - old_index) + 1)
}

/// Where one version of a file differs from an earlier one, by line, in byte
/// offsets into the later version.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Each line added or modified, without its line ending, as its half-open
    /// byte range `[start, end)`.
    pub added: Vec<[usize; 2]>,

    /// Where each run of removed lines was: the start of the line after it, or
    /// the end of the text.
    pub removed: Vec<usize>,
}

/// Where `new` differs from `old`, compared line by line as [`hunks`] compares
/// them: a line whose line ending changed is modified, and one whose only
/// change is its spacing between words is not.
///
/// Lines that replace removed ones count as modified, and only a run of removed
/// lines with nothing in its place counts as removed.
pub fn changes(old: &str, new: &str) -> Changes {
    let (before, after) = (Text::new(old), Text::new(new));
    // `DiffOp` counts lines from 0, and `Lines` from 1.
    let start = |index: usize| {
        after
            .lines
            .line_range(index + 1)
            .map_or(new.len(), |line| line.start)
    };

    let mut changes = Changes::default();
    for op in line_ops(&before.shown(), &after.shown()) {
        match op {
            DiffOp::Equal { .. } => {}
            DiffOp::Delete { new_index, .. } => changes.removed.push(start(new_index)),
            DiffOp::Insert {
                new_index, new_len, ..
            }
            | DiffOp::Replace {
                new_index, new_len, ..
            } => changes.added.extend(
                (new_index + 1..=new_index + new_len)
                    .filter_map(|number| after.lines.line_range(number))
                    .map(|line| [line.start, line.end]),
            ),
        }
    }

    changes
}

/// Return unified diff hunks from `old` to `new` with three lines of context.
///
/// Lines are compared using [`comparison_key`], so table rows whose only change
/// is inter-word spacing appear as context lines using `old`'s text.
/// Returns an empty string when no lines differ.
/// A final line without a line ending is followed by `\ No newline at end of
/// file`.
pub fn hunks(old: &str, new: &str) -> String {
    let (old, new) = (Text::new(old).shown(), Text::new(new).shown());
    let ops = line_ops(&old, &new);
    // The lines each hunk prints; its ops are the ones compared above.
    let diff = TextDiff::configure()
        .algorithm(ALGORITHM)
        .newline_terminated(true)
        .diff_slices(&old, &new);

    group_diff_ops(ops, CONTEXT_LINES)
        .into_iter()
        .filter(|ops| !ops.is_empty())
        .map(|ops| UnifiedDiffHunk::new(ops, &diff, true).to_string())
        .collect()
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
