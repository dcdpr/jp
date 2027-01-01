//! Convert the leading metadata block of an RFD, ticket, or wiki page into the
//! compact site header.
//!
//! ```markdown
//! # Conversation
//!
//! - **Status**: Reference
//! - **Date**: 2026-10-30
//! - **Label**: domain=conversation
//! - **Summary**: The words the project uses.
//! ```
//!
//! [`header`] parses the metadata block with `doc::metadata` and formats it
//! according to [`Kind`]:
//!
//! - RFDs and tickets render status badge, category, date, and authors on one
//!   line, leaving `Summary` to index pages.
//! - Wiki pages place a status badge letter after the title and move `Summary`,
//!   `Authors`, and `Date` to a footer at the end of the page.
//! - Labels are emitted via `<DocLabels />`, and ticket headers append
//!   `<TicketChildren />`.
//! - `Parent` on wiki pages and tickets is omitted here because the site
//!   renders breadcrumbs above the title.
//! - Any other non-empty field (such as `Extends`) renders on its own line with
//!   inline Markdown preserved.
//!
//! Matches the layout produced by `meta-header.mjs` for markdown-it pages.

use std::ops::Range;

use doc::metadata::{self, Field};
use md_html::{Options, render_fragments};

use crate::{
    page::{Kind, Part},
    source::Source,
};

/// Field keys shown on the status line of an RFD or ticket, in display order.
const LINE: [&str; 4] = ["status", "category", "date", "authors"];

/// Field keys shown in the footer of a wiki page, in display order.
const FOOTER: [&str; 3] = ["summary", "authors", "date"];

/// Parsed metadata block laid out for the documentation site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Header {
    /// Byte range of the metadata block in the original source.
    pub block: Range<usize>,

    /// Rendered header parts replacing the metadata block.
    pub parts: Vec<Part>,

    /// Status badge HTML appended to a wiki page title.
    pub status: Option<String>,

    /// Footer HTML appended to the end of a wiki page.
    pub footer: Option<String>,
}

/// Destination slot for a metadata field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Collected into `<DocLabels />`.
    Labels,

    /// Shown on the status line for RFDs and tickets, or after the title for
    /// wiki status.
    StatusLine,

    /// Rendered in the footer of a wiki page.
    Footer,

    /// Rendered on its own line below the title.
    Standalone,

    /// Omitted from the document header (parent breadcrumbs and index summaries
    /// render elsewhere).
    Omitted,
}

/// Metadata fields grouped by destination slot in source order.
///
/// `line` and `footer` keep only the first occurrence of each lowercase key.
#[derive(Default)]
struct Placed<'a> {
    labels: Vec<String>,
    line: Vec<(String, &'a Field)>,
    footer: Vec<(String, &'a Field)>,
    lone: Vec<&'a Field>,
}

/// Build the compact [`Header`] for `source` according to `kind`, or return
/// `None` if the document has no metadata block.
///
/// Uses `options` when rendering field values so inline links and mention links
/// match the document body.
pub(crate) fn header(source: &Source<'_>, kind: Kind, options: &Options) -> Option<Header> {
    let block = metadata::block(&source.lines);
    let fields = metadata::Header::of(&source.lines).fields();
    if fields.is_empty() {
        return None;
    }
    let mut placed = place_all(&fields, kind);
    placed
        .footer
        .sort_by_key(|(key, _)| FOOTER.iter().position(|name| name == key));

    // Render inline Markdown for lone fields followed by footer fields.
    let ranges: Vec<Range<usize>> = placed
        .lone
        .iter()
        .copied()
        .chain(placed.footer.iter().map(|(_, field)| *field))
        .map(|field| value_range(source, field))
        .collect();
    let mut values = render_fragments(source.text, options, &ranges).into_iter();
    let lone: String = placed
        .lone
        .iter()
        .zip(values.by_ref())
        .map(|(field, value)| field_line(&field.key, &value))
        .collect();
    let footer: String = placed
        .footer
        .iter()
        .zip(values)
        .map(|((key, field), value)| footer_line(key, field, &value))
        .collect();

    let status = placed
        .line
        .first()
        .filter(|(_, field)| kind == Kind::Wiki && !field.value.is_empty())
        .map(|(_, field)| status_letter(&field.value));
    let last = block.end - 1;

    Some(Header {
        block: source.line_start(block.start)..source.line_start(last) + source.lines[last].len(),
        parts: block_parts(kind, &placed, lone),
        status,
        footer: (!footer.is_empty())
            .then(|| format!("<div class=\"doc-meta-footer\">{footer}</div>\n")),
    })
}

/// Determine the destination slot for lowercase field `key` on a page of
/// `kind`.
fn place(key: &str, kind: Kind) -> Place {
    let wiki = kind == Kind::Wiki;
    match key {
        "label" => Place::Labels,
        _ if wiki && FOOTER.contains(&key) => Place::Footer,
        "parent" if kind != Kind::Rfd => Place::Omitted,
        "summary" => Place::Omitted,
        "status" if wiki => Place::StatusLine,
        _ if !wiki && LINE.contains(&key) => Place::StatusLine,
        _ => Place::Standalone,
    }
}

/// Partition `fields` into destination slots for `kind`.
///
/// Empty values are skipped for labels, lone fields, and footer fields.
fn place_all(fields: &[Field], kind: Kind) -> Placed<'_> {
    let mut placed = Placed::default();
    for field in fields {
        let key = field.key.to_lowercase();
        let valued = !field.value.is_empty();
        let first = |seen: &[(String, &Field)]| !seen.iter().any(|(name, _)| *name == key);

        match place(&key, kind) {
            Place::Labels if valued => placed.labels.push(metadata::unescape(&field.value)),
            Place::StatusLine if first(&placed.line) => placed.line.push((key, field)),
            Place::Footer if valued && first(&placed.footer) => placed.footer.push((key, field)),
            Place::Standalone if valued => placed.lone.push(field),
            _ => {}
        }
    }

    placed
}

/// Assemble the [`Part`] sequence replacing the metadata block: status line,
/// `<DocLabels />`, and `lone` fields inside `.doc-meta`, plus `<TicketChildren
/// />` for tickets.
fn block_parts(kind: Kind, placed: &Placed<'_>, lone: String) -> Vec<Part> {
    let line = if kind == Kind::Wiki {
        String::new()
    } else {
        status_line(&placed.line)
    };
    let labels = (!placed.labels.is_empty()).then(|| {
        format!(
            "<DocLabels kind=\"{}\" labels=\"{}\" />",
            kind.as_str(),
            encode_labels(&placed.labels)
        )
    });

    let mut parts = vec![];
    if !line.is_empty() || labels.is_some() || !lone.is_empty() {
        parts.push(Part::Template("<div class=\"doc-meta\">".to_owned()));
        parts.extend(Some(line).filter(|line| !line.is_empty()).map(Part::Html));
        parts.extend(labels.map(Part::Template));
        parts.extend(Some(lone).filter(|lone| !lone.is_empty()).map(Part::Html));
        parts.push(Part::Template("</div>".to_owned()));
    }
    if kind == Kind::Ticket {
        parts.push(Part::Template("<TicketChildren />".to_owned()));
    }

    parts
}

/// Return the source byte range of the value of `field`, spanning any wrapped
/// continuation lines.
fn value_range(source: &Source<'_>, field: &Field) -> Range<usize> {
    let first = source.lines[field.lines.start];
    let last = field.lines.end - 1;
    let end = source.line_start(last) + source.lines[last].trim_end().len();

    // Metadata lines follow `- **Key**: value`.
    let after_key = first.find("**:").map_or(first.len(), |at| at + "**:".len());
    let value = first[after_key..].trim_start();
    let start = source.line_start(field.lines.start) + (first.len() - value.len());

    start..end.max(start)
}

/// Render the single-line status bar for an RFD or ticket: status badge,
/// category, date, and author names without email addresses.
///
/// `shown` maps lowercase field keys to their parsed fields.
fn status_line(shown: &[(String, &Field)]) -> String {
    let parts: String = LINE
        .iter()
        .filter_map(|key| {
            let (_, field) = shown.iter().find(|(name, _)| name == key)?;
            let value = &field.value;

            match *key {
                _ if value.is_empty() => None,
                "status" => Some(format!(
                    "<span class=\"doc-badge doc-badge--{}\">{}</span>",
                    escape(&class_key(value)),
                    escape(value)
                )),
                "authors" => Some(format!(
                    "<span class=\"doc-meta-authors\">{}</span>",
                    escape(&metadata::unescape(&strip_email_addresses(value)))
                )),
                _ => Some(format!(
                    "<span class=\"doc-meta-{key}\">{}</span>",
                    escape(&metadata::unescape(value))
                )),
            }
        })
        .collect();
    if parts.is_empty() {
        return parts;
    }

    format!("<p class=\"doc-meta-line\">{parts}</p>\n")
}

/// Render a standalone metadata field with its pre-rendered HTML `value`.
fn field_line(key: &str, value: &str) -> String {
    format!(
        "<p class=\"doc-meta-field\"><span class=\"doc-meta-key\">{}</span>{value}</p>\n",
        escape(key)
    )
}

/// Render a wiki footer line for `field` (lowercase `key`), stripping email
/// addresses from `authors`.
fn footer_line(key: &str, field: &Field, value: &str) -> String {
    if key != "authors" {
        return field_line(&field.key, value);
    }

    let names = metadata::unescape(&strip_email_addresses(&field.value));
    field_line(&field.key, &escape(&names))
}

/// Render a wiki status badge with a tooltip explaining the status.
///
/// The letter is stored in `data-letter` and displayed via CSS so it does not
/// pollute the page title or search index text.
fn status_letter(status: &str) -> String {
    let kind = class_key(status);
    let meaning = match kind.as_str() {
        "reference" => "Reference: describes the system as it is, and changes with it",
        "snapshot" => "Snapshot: dated research, not kept up to date with the system",
        "archived" => "Archived: retired, and kept so links to it still work",
        _ => status,
    };
    let letter: String = status
        .chars()
        .take(1)
        .flat_map(char::to_uppercase)
        .collect();

    format!(
        "<span class=\"doc-status doc-status--{}\" data-letter=\"{}\" role=\"img\" \
         aria-label=\"{}\" title=\"{}\"></span>",
        escape(&kind),
        escape(&letter),
        escape(status),
        escape(meaning),
    )
}

/// Convert a status label to a lowercase hyphen-separated CSS suffix (e.g. `In
/// Progress` -> `in-progress`).
fn class_key(value: &str) -> String {
    value
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
}

/// Strip angle-bracketed email addresses from an authors string (`Name <email>`
/// -> `Name`).
fn strip_email_addresses(authors: &str) -> String {
    let mut names = String::with_capacity(authors.len());
    let mut rest = authors;
    while let Some(open) = rest.find('<') {
        let Some(close) = rest[open..].find('>') else {
            break;
        };
        names.push_str(rest[..open].trim_end());
        rest = &rest[open + close + 1..];
    }
    names.push_str(rest);

    names
}

/// Encode `labels` as space-separated `encodeURIComponent`-compatible tokens
/// for an HTML attribute.
///
/// Percent-encoding prevents label values from breaking attribute quotes,
/// opening tags, or triggering Vue `{{ }}` interpolation.
fn encode_labels(labels: &[String]) -> String {
    labels
        .iter()
        .map(|label| {
            let mut encoded = String::with_capacity(label.len());
            for byte in label.bytes() {
                if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
                    encoded.push(char::from(byte));
                } else {
                    encoded.push_str(&format!("%{byte:02X}"));
                }
            }
            encoded
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Escape HTML special characters (`&`, `<`, `>`, `"`, `'`) in `text`.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for char_ in text.chars() {
        match char_ {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(char_),
        }
    }

    escaped
}

#[cfg(test)]
#[path = "header_tests.rs"]
mod tests;
