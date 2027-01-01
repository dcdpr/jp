//! Reading ticket documents.
//!
//! [`document`] is the entry point: it splits a file into its metadata block,
//! its description, and its comments.
//! Everything here is pure — the caller supplies the text.
//!
//! The metadata block is read the way `doc::metadata` reads every document's,
//! RFDs and wiki pages included: from its first field line to the blank line
//! that closes it, a value wrapped onto more lines read whole, and keys matched
//! without case.
//!
//! Comment boundaries are found structurally rather than by looking for the
//! decorative `## Comments` heading: a boundary is a line of five or more
//! dashes at column zero, a blank line, then a metadata block carrying both
//! `From` and `Date`.
//! Lines inside fenced code blocks never count, so a comment quoting a ticket
//! file doesn't split the one it lives in.

use std::ops::Range;

use doc::metadata::{self, Field, Header, split, unescape};

use crate::{Comment, LABEL_KEY, Labels, Metadata, ParseError, Ticket, TicketId};

/// Read a ticket document.
pub fn document(source: &str) -> Result<Ticket, ParseError> {
    let doc = Doc::new(source);
    let title = doc.title()?;
    let header = doc.metadata_range().ok_or(ParseError::MissingMetadata)?;
    let metadata = metadata(Header::of(&doc.lines).fields())?;

    let boundaries = doc.boundaries();
    let description_end = boundaries.first().copied().unwrap_or(doc.lines.len());
    let description = without_comments_heading(doc.text(header.end..description_end));

    let comments = boundaries
        .iter()
        .enumerate()
        .map(|(index, &start)| {
            let end = boundaries
                .get(index + 1)
                .copied()
                .unwrap_or(doc.lines.len());
            doc.comment(start..end)
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Ticket {
        title,
        metadata,
        description,
        comments,
    })
}

/// Count the comments in a ticket document.
///
/// Cheaper than [`document`] and tolerant of a malformed header, so it can run
/// on a file that is about to be appended to rather than validated.
#[must_use]
pub fn comment_count(source: &str) -> usize {
    Doc::new(source).boundaries().len()
}

/// Return the 0-based line index where the first comment separator begins, or
/// the total line count if the ticket has no comments.
///
/// Tolerates malformed metadata headers without returning an error.
#[must_use]
pub fn description_end(source: &str) -> usize {
    let doc = Doc::new(source);

    doc.boundaries().first().copied().unwrap_or(doc.lines.len())
}

/// The title from a document's `# Title` heading.
///
/// Tolerant of a malformed header, like [`comment_count`], so a caller that
/// only needs to name a ticket doesn't have to be able to read the rest of it.
/// Returns `None` when the first non-empty line isn't a level-one heading.
#[must_use]
pub fn title(source: &str) -> Option<String> {
    Doc::new(source).title().ok()
}

/// The labels a document's metadata block carries.
///
/// Tolerant of a malformed header, like [`comment_count`], so a hand-mangled
/// ticket can still be relabelled rather than having to be repaired first.
/// Returns them as written: checking against the vocabulary is a write-time
/// concern, and a listing that hid a label the file carries would disagree with
/// the file.
#[must_use]
pub fn labels(source: &str) -> Labels {
    Labels::from_tokens_lossy(label_tokens(source)).0
}

/// The value of every label line in a document's metadata block, as written.
///
/// Keeps a value that isn't a well-formed label, so a caller can report it.
/// Tolerant of a malformed header, as [`labels`] is.
#[must_use]
pub fn label_tokens(source: &str) -> Vec<String> {
    let lines: Vec<&str> = source.lines().collect();

    Header::of(&lines)
        .values(LABEL_KEY)
        .iter()
        .map(|value| unescape(value))
        .collect()
}

/// The line range of the metadata block under the title heading: from its first
/// `- **Key**: Value` line to the blank line that closes it.
///
/// Returns `None` when there is no such line before the first section heading.
#[must_use]
pub fn metadata_range(source: &str) -> Option<Range<usize>> {
    Doc::new(source).metadata_range()
}

/// A line of five or more dashes at column zero: the shape that opens a
/// comment.
fn is_separator(line: &str) -> bool {
    let trimmed = line.trim_end();
    trimmed.len() >= 5 && trimmed.chars().all(|c| c == '-')
}

/// A document, indexed by line, with each line marked as inside or outside a
/// fenced code block.
struct Doc<'a> {
    lines: Vec<&'a str>,
    fenced: Vec<bool>,
}

impl<'a> Doc<'a> {
    fn new(source: &'a str) -> Self {
        let lines: Vec<&str> = source.lines().collect();
        let mut fences = Fences::default();
        let fenced = lines.iter().map(|line| fences.consume(line)).collect();

        Self { lines, fenced }
    }

    /// The title from the `# Title` heading.
    ///
    /// A ticket's id is not in its document — it lives in the filename, so
    /// there is exactly one place that names the ticket and nothing to keep in
    /// step.
    fn title(&self) -> Result<String, ParseError> {
        self.lines
            .iter()
            .find(|line| !line.trim().is_empty())
            .and_then(|line| line.strip_prefix("# "))
            .map(|title| title.trim().to_owned())
            .ok_or(ParseError::MissingTitle)
    }

    fn metadata_range(&self) -> Option<Range<usize>> {
        let block = metadata::block(&self.lines);

        (!block.is_empty()).then_some(block)
    }

    /// Line indices at which a comment starts.
    fn boundaries(&self) -> Vec<usize> {
        (0..self.lines.len())
            .filter(|&i| !self.fenced[i] && self.is_boundary(i))
            .collect()
    }

    fn is_boundary(&self, index: usize) -> bool {
        if !is_separator(self.lines[index]) {
            return false;
        }
        if !self
            .lines
            .get(index + 1)
            .is_some_and(|line| line.trim().is_empty())
        {
            return false;
        }

        let mut from = false;
        let mut date = false;
        for line in self.lines.iter().skip(index + 2) {
            let Some((key, _)) = split(line) else {
                break;
            };
            from |= key.eq_ignore_ascii_case("from");
            date |= key.eq_ignore_ascii_case("date");
        }

        from && date
    }

    /// Read the comment spanning `range`, which starts at its separator line.
    fn comment(&self, range: Range<usize>) -> Result<Comment, ParseError> {
        let meta_start = (range.start + 2).min(range.end);
        let meta_end = (meta_start..range.end)
            .find(|&i| split(self.lines[i]).is_none())
            .unwrap_or(range.end);

        let mut from = None;
        let mut date = None;
        let mut re = None;
        for (key, value) in (meta_start..meta_end).filter_map(|i| split(self.lines[i])) {
            match key.to_ascii_lowercase().as_str() {
                "from" => from = Some(value.to_owned()),
                "date" => date = Some(value.to_owned()),
                "re" => re = Some(value.to_owned()),
                _ => {}
            }
        }

        Ok(Comment {
            from: from.ok_or(ParseError::MissingField("From"))?,
            date: date.ok_or(ParseError::MissingField("Date"))?,
            re,
            body: self.text(meta_end..range.end),
        })
    }

    fn text(&self, range: Range<usize>) -> String {
        self.lines
            .get(range)
            .unwrap_or_default()
            .join("\n")
            .trim()
            .to_owned()
    }
}

/// Drop the decorative `## Comments` heading a writer leaves above the first
/// comment.
///
/// The heading is not part of the description, and the boundary scan doesn't
/// look at it either — it exists so the file reads well.
fn without_comments_heading(text: String) -> String {
    text.strip_suffix("## Comments")
        .map(|rest| rest.trim_end().to_owned())
        .unwrap_or(text)
}

/// Build a [`Metadata`] from the fields of a ticket's header.
///
/// Unknown keys are ignored: the file keeps them, and a write only ever
/// replaces the lines of the field it targets.
fn metadata(fields: Vec<Field>) -> Result<Metadata, ParseError> {
    let mut status = None;
    let mut label_tokens = vec![];
    let mut authors = None;
    let mut date = None;
    let mut promoted_to = None;
    let mut github = None;
    let mut parent = None;

    for Field { key, value, .. } in fields {
        match key.to_ascii_lowercase().as_str() {
            "status" => status = Some(value.parse()?),
            // Repeated once per pair, so every occurrence contributes rather
            // than the last one winning.
            "label" => label_tokens.push(unescape(&value)),
            "authors" => authors = Some(value),
            "date" => date = Some(value),
            "promoted to" => promoted_to = Some(value),
            "github" => github = Some(value),
            "parent" => {
                parent = Some(
                    value
                        .parse::<TicketId>()
                        .map_err(|_| ParseError::InvalidValue {
                            field: "Parent",
                            value,
                        })?,
                );
            }
            _ => {}
        }
    }

    Ok(Metadata {
        status: status.ok_or(ParseError::MissingField("Status"))?,
        labels: Labels::from_tokens_lossy(label_tokens).0,
        authors: authors.ok_or(ParseError::MissingField("Authors"))?,
        date: date.ok_or(ParseError::MissingField("Date"))?,
        promoted_to,
        github,
        parent,
    })
}

/// Tracks fenced code block state while walking a document line by line.
#[derive(Default)]
pub(crate) struct Fences {
    open: Option<(char, usize)>,
}

impl Fences {
    /// Feed the next line, reporting whether it belongs to a fenced code block.
    ///
    /// The opening and closing fences count as inside, so a `-----` sitting
    /// between them is never read as a comment boundary.
    pub(crate) fn consume(&mut self, line: &str) -> bool {
        let Some((char_, count, has_info)) = fence(line) else {
            return self.open.is_some();
        };

        match self.open {
            // A closing fence matches the opener's character, is at least as
            // long, and carries no info string.
            Some((open_char, open_count))
                if char_ == open_char && count >= open_count && !has_info =>
            {
                self.open = None;
                true
            }
            Some(_) => true,
            None => {
                self.open = Some((char_, count));
                true
            }
        }
    }
}

/// Read a line as a code fence delimiter: its character, its run length, and
/// whether an info string follows.
fn fence(line: &str) -> Option<(char, usize, bool)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }

    let char_ = trimmed.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let count = trimmed.chars().take_while(|c| *c == char_).count();
    if count < 3 {
        return None;
    }

    Some((char_, count, !trimmed[count..].trim().is_empty()))
}

#[cfg(test)]
#[path = "parse_tests.rs"]
mod tests;
