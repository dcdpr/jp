//! In-repo tickets: work items tracked as markdown files under `docs/ticket/`.
//!
//! A ticket is a single file, `docs/ticket/<id>-slug.md`, holding a metadata
//! block, a description, and an append-only list of comments:
//!
//! ```markdown
//! # Tool call header misaligned
//!
//! - **Status**: Todo
//! - **Authors**: John Doe
//! - **Date**: 2026-08-05
//! - **Label**: type=bug
//!
//! The header renders one column left of the body below 80 columns.
//!
//! ## Comments
//!
//! -----
//!
//! - **From**: john
//! - **Date**: 2026-08-05T14:03:11Z
//!
//! Reproduced at 72 columns. Not at 80.
//! ```
//!
//! A comment starts at a line of five or more dashes followed by a blank line
//! and a metadata block carrying both `From` and `Date`; everything before the
//! first such boundary is the description.
//! Each comment opens with its own separator, so writing one appends the
//! separator, the metadata, and the body, leaving everything above untouched.
//!
//! [`id`] defines the identifier, [`parse`] reads a document, [`render`] writes
//! one, [`store`] holds the file operations (create, comment, close, list,
//! import), [`board`] holds the order within each column of the board, and
//! [`import`] carries the rules for content that comes from upstream.
//! The id format, the [`epoch`] a directory's ids count time from, and id
//! allocation are the `doc` crate's.
//!
//! Labels are `key=value` annotations from [`jp_label`], and are how a board
//! classifies its tickets: what kind of work a ticket is, which part of the
//! system it touches.
//! The board's vocabulary is the caller's to read, from wherever it keeps its
//! configuration, and a label write takes it as a [`Vocabulary`].
//!
//! The id is in the filename and nowhere else, so renaming a ticket is a rename
//! and there is no second copy to keep in step.
//!
//! A ticket can sit under another, its parent, by naming it in a `Parent`
//! field; [`parent`] holds the rules that relation keeps.
//!
//! A description can hold a checklist, as markdown task-list items;
//! [`checklist`] reads it and checks its items off.
//! Its progress is counted from the text each time, never stored.
//!
//! The format is specified in `docs/rfd/100-in-repo-ticket-tracking.md`.

use std::{fmt, str::FromStr};

use serde::Serialize;

pub mod board;
pub mod check;
pub mod checklist;
pub mod id;
pub mod import;
pub mod parent;
pub mod parse;
pub mod render;
pub mod store;

pub use doc::epoch::{self, Epoch};
pub use id::TicketId;
pub use jp_label::{
    Condition, Direction, Labels, Selector, SortKey, Unique, ValueType, Vocabulary,
};

/// The metadata key one label is written under.
///
/// Singular, and repeated once per `key=value` pair, so no line grows with the
/// number of labels a ticket carries.
pub const LABEL_KEY: &str = "Label";

/// The metadata key a ticket names its parent under.
pub const PARENT_KEY: &str = "Parent";

/// Where a ticket sits on the board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Status {
    Todo,
    #[serde(rename = "In Progress")]
    InProgress,
    Done,
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Todo => "Todo",
            Self::InProgress => "In Progress",
            Self::Done => "Done",
        })
    }
}

impl FromStr for Status {
    type Err = ParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s
            .trim()
            .to_ascii_lowercase()
            .replace(['-', '_'], " ")
            .as_str()
        {
            "todo" => Ok(Self::Todo),
            "in progress" | "inprogress" => Ok(Self::InProgress),
            "done" => Ok(Self::Done),
            _ => Err(ParseError::InvalidValue {
                field: "Status",
                value: s.to_owned(),
            }),
        }
    }
}

/// A ticket's metadata block.
///
/// The repository owns every field here: a GitHub import replaces the title,
/// description, and comments, and leaves this block alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Metadata {
    pub status: Status,
    /// The labels the ticket carries.
    ///
    /// Read as written, without checking them against the vocabulary: a
    /// hand-edited ticket can name a label the vocabulary doesn't define, and
    /// dropping it here would make the listing disagree with the file.
    pub labels: Labels,
    pub authors: String,
    pub date: String,
    pub promoted_to: Option<String>,
    pub github: Option<String>,
    /// The ticket this one sits under.
    ///
    /// The child names its parent and the parent names nothing, so a parent's
    /// children are found by reading the other tickets.
    pub parent: Option<TicketId>,
}

/// The parts of a ticket that are settled when it is filed.
///
/// A struct rather than a run of positional arguments: four of these are
/// strings, and at a call site nothing would catch two of them being swapped.
pub struct NewTicket<'a> {
    pub title: &'a str,
    pub authors: &'a str,
    pub date: &'a str,
    pub labels: &'a Labels,
    pub description: &'a str,
    pub parent: Option<TicketId>,
}

/// One comment on a ticket.
///
/// `from` is a short handle (`john`, `jp`); imported GitHub comments use
/// `gh:username`.
/// `re` holds the comment being replied to, as `#1`, where the number is the
/// 1-based position of that comment in the file.
/// A reply always targets a comment on the same ticket, so it names no id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Comment {
    pub from: String,
    pub date: String,
    pub re: Option<String>,
    pub body: String,
}

/// A parsed ticket document.
///
/// Carries no id: that is the filename's, and a caller who read the file has it
/// already.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ticket {
    pub title: String,
    pub metadata: Metadata,
    pub description: String,
    pub comments: Vec<Comment>,
}

impl Ticket {
    /// Whether `query` appears in the title, the description, or a comment,
    /// ignoring case.
    ///
    /// The metadata block is not searched: labels and status have filters of
    /// their own.
    #[must_use]
    pub fn mentions(&self, query: &str) -> bool {
        let query = query.to_lowercase();
        let contains = |text: &str| text.to_lowercase().contains(&query);

        contains(&self.title)
            || contains(&self.description)
            || self.comments.iter().any(|comment| contains(&comment.body))
    }

    /// How many of the checklist items in the description are checked, or
    /// `None` when it holds none.
    #[must_use]
    pub fn checklist(&self) -> Option<checklist::Progress> {
        checklist::progress(&self.description)
    }
}

/// A document that doesn't hold a well-formed ticket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// The document doesn't open with a `# Title` heading.
    MissingTitle,
    /// The title heading isn't followed by a metadata block.
    MissingMetadata,
    /// A required metadata field is absent.
    MissingField(&'static str),
    /// A metadata field holds a value the format doesn't define.
    InvalidValue { field: &'static str, value: String },
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingTitle => f.write_str("Ticket does not open with a `# Title` heading."),
            Self::MissingMetadata => {
                f.write_str("Ticket title is not followed by a metadata block.")
            }
            Self::MissingField(field) => write!(f, "Ticket is missing the `{field}` field."),
            Self::InvalidValue { field, value } => {
                write!(f, "`{value}` is not a valid `{field}` value.")
            }
        }
    }
}

impl std::error::Error for ParseError {}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
