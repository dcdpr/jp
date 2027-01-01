//! What the server answers with, and the vocabulary a review is described in.
//!
//! An answer the server leaves a field out of reads back as that field's
//! default, and a field this crate doesn't know is ignored, so a client keeps
//! reading what a newer server adds.

use std::{collections::BTreeMap, fmt};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{automation::Automation, rename::Rename};

/// What `GET /api/reviews` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    /// The name of the workspace the server serves: its root directory's.
    pub workspace: String,

    /// Every review that can be read, oldest first.
    pub reviews: Vec<Summary>,

    /// The reviews the store holds and can't read, and why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<Unreadable>,
}

/// A review the store holds and can't read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unreadable {
    pub id: String,
    pub error: String,
}

/// What every record of a review opens with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Head {
    /// The review: `R-1h4k2m9`.
    pub id: String,
    pub title: String,
    pub status: State,
    pub author: String,
    pub created_at: DateTime<Utc>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<DateTime<Utc>>,

    /// Files in the latest version of the review, relative to the workspace
    /// root.
    pub files: Vec<String>,

    /// Comparison that produces the review files, or `None` for a review of
    /// named files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison: Option<ComparisonRef>,
}

/// Configured comparison and arguments used by a comparison review.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComparisonRef {
    /// Comparison name under `plugins.command.review.options.comparisons`.
    pub name: String,

    /// Argument values for `{name}` placeholders in the comparison commands.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub args: BTreeMap<String, String>,
}

/// A review in a listing, which is also what starting or closing one answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    #[serde(flatten)]
    pub head: Head,

    /// The number of the latest version.
    pub latest: u32,

    /// Base version that the latest version compares against, or the version
    /// labelled `base` in a named-file review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<u32>,

    pub comments: Counts,

    /// The number of the pass running on the review, if one is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<u32>,
}

/// How many of a review's comments stand where.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    /// Pending proposals from a delegated review, awaiting the reviewer's
    /// answer.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub proposed: usize,
    pub draft: usize,
    pub open: usize,
    pub resolved: usize,

    /// Proposals dismissed by the reviewer without sharing them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dismissed: usize,
}

/// Predicate for skipping zero counts during serialization.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes a reference"
)]
fn is_zero(count: &usize) -> bool {
    *count == 0
}

/// What `GET /api/reviews/{id}` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetailReply {
    /// The name of the workspace the server serves: its root directory's.
    pub workspace: String,

    /// The review's revision, which goes up with every change to it.
    pub revision: u64,

    /// Active pass or delegated review, if one is running.
    pub running: Option<Running>,

    /// Whether a tracked file differs in the working tree from the latest
    /// version; always `false` while a pass is running, since its end records
    /// the files.
    ///
    /// A tracked file that cannot be read counts as differing.
    pub working_tree_changed: bool,

    /// Tracked file paths missing from the working tree (deleted or moved).
    /// Always empty while a pass is running.
    ///
    /// Use `POST /api/reviews/{id}/renames` to record a moved file's new path.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,

    /// Configured delegated review profiles on the server; empty when none are
    /// configured.
    ///
    /// Included on every poll because the review's revision does not reflect
    /// server configuration changes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<Profile>,

    /// The automated review running on the review, if one is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation: Option<Automating>,

    /// What an automated review runs with unless its request says otherwise,
    /// from `plugins.command.review.options.automate`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automate: Option<AutomateDefaults>,

    /// Review detail; omitted when the caller already holds the current
    /// revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Detail>,
}

/// The automated review running on a review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Automating {
    /// Automated review number.
    pub number: u32,

    /// Whether this server drives it and can end it via `POST
    /// /api/reviews/{id}/stop`.
    pub stoppable: bool,

    /// The run it waits to start; absent while a run of it is running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<Upcoming>,
}

/// The run an automated review waits to start, as the server's clock counts
/// down to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Upcoming {
    pub round: u32,
    pub kind: RunKind,

    /// The number the pass or delegated review takes when it starts.
    pub number: u32,

    /// Seconds until it starts, by the server's clock; `0` once it is due.
    pub in_secs: u64,
}

/// What an automated review runs with unless its request says otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomateDefaults {
    pub max_rounds: u32,
    pub escalate: bool,
}

/// Active pass or delegated review on a review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Running {
    /// Kind of turn running; defaults to [`RunKind::Pass`].
    #[serde(default)]
    pub kind: RunKind,

    /// Pass or delegated review number.
    pub number: u32,

    /// Conversation ID for the turn, once assigned by the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,

    /// Whether this server owns the process and can stop it via `POST
    /// /api/reviews/{id}/stop`.
    pub stoppable: bool,
}

/// Kind of turn running on a review.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunKind {
    /// Review pass answered by the assistant.
    #[default]
    Pass,

    /// Delegated review in which a model proposes comments for the reviewer.
    Delegation,
}

/// A review, with its comments placed in one version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Detail {
    #[serde(flatten)]
    pub head: Head,

    pub revision: u64,

    /// The version the comments are placed in.
    pub version: u32,

    pub versions: Vec<Version>,

    /// Recorded tracked-file renames in chronological order.
    ///
    /// `files` and all other paths in the review already reflect each file's
    /// current tracked path.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub renames: Vec<Rename>,

    /// The conversation the review's passes run in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub passes: Vec<Pass>,

    /// Every delegated review, in the order they were started.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub delegations: Vec<Delegation>,

    /// Every automated review, in the order they were started.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub automations: Vec<Automation>,

    pub comments: Vec<Comment>,

    /// The passages the reviewer approved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvals: Vec<Approval>,

    /// How far the reviewer has read each file they said so of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_until: Vec<ReadUntil>,
}

/// A snapshot of the review's files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub number: u32,

    /// Set to `base` for a base version (either `base`-command output or the
    /// base side of a comparison).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,

    pub created_at: DateTime<Utc>,

    /// Base version number that a comparison working-tree version compares
    /// against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<u32>,

    /// Files listed in this version and their content metadata.
    ///
    /// A version with a `base` lists only files that differ from that base; any
    /// file omitted here but present in the base version inherits the base
    /// content.
    pub files: BTreeMap<String, FileEntry>,
}

/// Recorded state of a single file in a version.
///
/// Serializes as a bare blob hash (`"ab12…"`) or `null` for a plain text or
/// absent file without extra metadata, and as a JSON object otherwise:
///
/// ```json
/// { "blob": "ab12…", "from": "src/old.rs", "generated": true }
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "StoredEntry", into = "StoredEntry")]
pub struct FileEntry {
    pub content: FileContent,

    /// Path of the file in the base version when detected as a rename.
    pub from: Option<String>,

    /// Whether the file path matches a `generated` glob pattern in the plugin
    /// options.
    pub generated: bool,
}

/// Content state of a file when a version was recorded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum FileContent {
    /// No file exists at this path.
    #[default]
    Absent,

    /// UTF-8 text stored in the blob identified by this SHA-256 hash.
    Text(String),

    /// Non-UTF-8 (binary) content identified by hash and not stored as a blob.
    ///
    /// Contains the SHA-256 hash when the file was read from disk, the
    /// comparison-provided hash when reported by a diff, or an empty string if
    /// neither is available.
    Binary(String),
}

impl FileEntry {
    /// Create a plain entry with `content` that is neither renamed nor
    /// generated.
    #[must_use]
    pub fn new(content: FileContent) -> Self {
        Self {
            content,
            from: None,
            generated: false,
        }
    }

    /// Return the blob hash for a text file, or `None` for an absent or binary
    /// file.
    #[must_use]
    pub fn blob(&self) -> Option<&str> {
        match &self.content {
            FileContent::Text(hash) => Some(hash),
            FileContent::Absent | FileContent::Binary(_) => None,
        }
    }

    /// Return `true` if a file exists at this path (text or binary).
    #[must_use]
    pub fn exists(&self) -> bool {
        self.content != FileContent::Absent
    }

    /// Return `true` if the file contains non-UTF-8 (binary) content.
    #[must_use]
    pub fn is_binary(&self) -> bool {
        matches!(self.content, FileContent::Binary(_))
    }
}

/// Serialized form of [`FileEntry`].
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum StoredEntry {
    /// Blob hash for a text file, or `null` for an absent file.
    Plain(Option<String>),

    Full {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blob: Option<String>,

        #[serde(default, skip_serializing_if = "Option::is_none")]
        binary: Option<String>,

        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,

        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        generated: bool,
    },
}

impl From<Option<String>> for FileEntry {
    fn from(blob: Option<String>) -> Self {
        Self::new(blob.map_or(FileContent::Absent, FileContent::Text))
    }
}

impl From<StoredEntry> for FileEntry {
    fn from(stored: StoredEntry) -> Self {
        match stored {
            StoredEntry::Plain(blob) => blob.into(),
            StoredEntry::Full {
                blob,
                binary,
                from,
                generated,
            } => Self {
                content: match (blob, binary) {
                    (Some(hash), _) => FileContent::Text(hash),
                    (None, Some(hash)) => FileContent::Binary(hash),
                    (None, None) => FileContent::Absent,
                },
                from,
                generated,
            },
        }
    }
}

impl From<FileEntry> for StoredEntry {
    fn from(entry: FileEntry) -> Self {
        let (blob, binary) = match entry.content {
            FileContent::Absent => (None, None),
            FileContent::Text(hash) => (Some(hash), None),
            FileContent::Binary(hash) => (None, Some(hash)),
        };
        if binary.is_none() && entry.from.is_none() && !entry.generated {
            return Self::Plain(blob);
        }

        Self::Full {
            blob,
            binary,
            from: entry.from,
            generated: entry.generated,
        }
    }
}

/// A batch of comments and replies sent to the assistant, and how the turn
/// answering them ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pass {
    pub number: u32,
    pub author: String,
    pub created_at: DateTime<Utc>,

    /// The version the pass was sent against.
    pub version: u32,

    /// The comments the pass sent, by number.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<u32>,

    /// The reviewer's message to the assistant beside the comments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,

    /// The conversation the pass's turn ran in, once the host named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,

    /// How the pass ended; absent while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<Ended>,
}

/// A delegated review turn in which a model reviews the files and proposes
/// comments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delegation {
    pub number: u32,

    /// Profile name (e.g. `rfd`).
    pub profile: String,

    pub author: String,
    pub created_at: DateTime<Utc>,

    /// File version reviewed; proposals are anchored to this version.
    pub version: u32,

    /// Reviewer's message to the delegate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,

    /// Conversation ID for the turn, once assigned by the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,

    /// Outcome once the turn finishes; `None` while running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<Ended>,
}

/// A configured profile for delegated reviews.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// Profile identifier used in requests (e.g. `rfd`).
    pub name: String,

    /// Display label (e.g. `RFD review`); falls back to `name` when
    /// unconfigured.
    pub label: String,

    /// Whether this profile is used when a request omits `profile`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
}

/// Provenance and reviewer decision for a comment proposed by a delegated
/// review.
///
/// The comment's `author` is set to the profile's display label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    /// Delegated review number that created this proposal.
    pub delegation: u32,

    /// Profile name used by that delegated review.
    pub profile: String,

    /// Timestamp when the reviewer endorsed the proposal; `None` while pending
    /// or if referred or dismissed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endorsed_at: Option<DateTime<Utc>>,

    /// Timestamp when the reviewer referred the proposal to the assistant for
    /// evaluation, without endorsing it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referred_at: Option<DateTime<Utc>>,

    /// Timestamp when the reviewer dismissed the proposal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismissed_at: Option<DateTime<Utc>>,

    /// Whether a dismissed proposal is still sent to the assistant for its
    /// opinion.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,

    /// Whether a referred proposal lets the assistant edit files for it when it
    /// agrees, instead of only evaluating it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edit: bool,

    /// The automated review that referred the proposal, unread by the reviewer;
    /// `None` when the reviewer answered it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation: Option<u32>,
}

/// How a pass ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ended {
    pub outcome: Outcome,
    pub at: DateTime<Utc>,

    /// The version recorded when the pass ended, which holds the assistant's
    /// edits; absent when the files couldn't be recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,

    /// What went wrong, for a pass that failed or lost its host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,

    /// The assistant's closing message, in Markdown: the last text it wrote in
    /// the pass's turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

/// A comment, with its anchor placed in the version shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    /// The comment: `R-1h4k2m9#2`.
    pub id: String,
    pub status: Status,
    pub role: Role,
    pub author: String,
    pub created_at: DateTime<Utc>,
    pub anchor: AnchorView,

    /// The text the anchor covers, in the version it was written against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,

    /// The comment, in Markdown; empty on a suggestion that needs no
    /// explanation.
    pub body: String,

    /// `body` rendered as HTML, raw HTML in it escaped.
    pub body_html: String,

    /// The text the comment suggests replacing its range with; empty to suggest
    /// deleting it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,

    /// Whether this comment is a question for the assistant to answer without
    /// editing files.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub question: bool,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<Reply>,

    /// Moves recorded for this comment after it was sent, in chronological
    /// order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moves: Vec<Move>,

    /// The reviewer's reply, held until the next pass sends it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_reply: Option<Reply>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<DateTime<Utc>>,

    /// For a comment a delegated review proposed, where it came from and how
    /// the reviewer answered it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<Proposal>,

    /// For a delegated review's proposed reply, the number of the comment it
    /// replies to; the pass that sends it moves it into that thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<u32>,
}

/// A recorded move of a sent comment to a different range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Move {
    /// File the comment was anchored to before the move.
    pub path: String,

    /// Line/column range before the move, in `version`.
    pub range: String,
    pub version: u32,

    pub role: Role,
    pub author: String,
    pub created_at: DateTime<Utc>,

    /// Number of replies in the thread when the move occurred.
    pub after: usize,
}

/// A reply to a comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub role: Role,
    pub author: String,
    pub created_at: DateTime<Utc>,

    /// The reply, in Markdown.
    pub body: String,

    /// `body` rendered as HTML, raw HTML in it escaped.
    pub body_html: String,

    /// What the assistant made of a reviewer's comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,

    /// The pass that sent the reviewer's reply, or the one the assistant wrote
    /// its reply during.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<u32>,

    /// Anchor for the change made by the assistant's reply, projected onto the
    /// displayed version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<ReplySite>,

    /// Anchor for a passage the assistant's reply refers to without editing it
    /// (such as code that answers a question), projected onto the displayed
    /// version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<ReplySite>,

    /// For a reply a delegated review proposed, where it came from and how the
    /// reviewer answered it; its `author` is the delegate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<Proposal>,

    /// Suggested replacement text attached to this reply, and its resolution
    /// state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<Suggestion>,
}

/// Replacement text suggested by the assistant without editing the file,
/// together with its resolution state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    /// Target range for the replacement, projected onto the displayed version.
    pub anchor: AnchorView,

    /// Original text at the target range in the version the suggestion was
    /// written against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,

    /// Replacement text for the target range, or an empty string to delete it.
    pub replacement: String,

    /// Timestamp when the reviewer applied the suggestion to the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_at: Option<DateTime<Utc>>,

    /// Timestamp when the reviewer rejected the suggestion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejected_at: Option<DateTime<Utc>>,

    /// Whether the reviewer can still apply or reject this suggestion.
    ///
    /// True only for the latest suggestion in an open comment's thread when it
    /// has been neither applied nor rejected.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending: bool,
}

/// Anchor and excerpt for a passage referenced or changed by an assistant's
/// reply, projected onto the displayed version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplySite {
    pub anchor: AnchorView,

    /// Excerpt of the passage from the version in which the reply was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
}

/// What a comment is on, as written, and where that falls in the version shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnchorView {
    /// The version the comment was written against.
    pub version: u32,

    /// The file; absent for a comment on the review as a whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,

    /// The range in `path` as of `version`; absent for a comment on the whole
    /// file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<String>,

    /// Where the anchor falls in the version shown; absent when it is outdated
    /// there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projected: Option<Placed>,

    pub outdated: bool,

    /// For an anchor outdated in the version shown, the latest version before
    /// it that still holds the anchor's text unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<Placed>,

    /// For an outdated range anchor, the successor lines standing in its place
    /// in the displayed version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<Replaced>,
}

/// Successor lines standing in the displayed version where an outdated range's
/// text was, computed from the line diff between the anchor's version and the
/// displayed version.
///
/// The anchor itself remains outdated: `Replaced` identifies the lines that
/// replaced the original text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replaced {
    /// First version in which the anchored text changed.
    pub version: u32,

    /// Pass whose turn modified the text; `None` when modified outside a pass
    /// turn (for example, by an edit saved before submitting a pass).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<u32>,

    /// 1-based line range standing in place of the original text; `None` when
    /// the lines were deleted with no replacement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<String>,

    /// Half-open UTF-8 byte range of `range`, excluding the final line ending;
    /// empty at the start of the following line when the text was deleted.
    pub bytes: [usize; 2],

    /// Source text covered by `range`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,

    /// Whole lines from the anchor's version that `text` replaced, widened to
    /// include each modified or deleted hunk overlapping the anchor so both
    /// sides compare line for line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
}

/// Where an anchor falls in a version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placed {
    /// Target version in which the anchor is placed.
    ///
    /// An anchor created on a comparison base version is placed in the base
    /// version that the displayed version compares against.
    pub version: u32,

    /// File path in `version` when the file was renamed after the anchor was
    /// created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<String>,

    /// The half-open UTF-8 byte range `range` covers in the version.
    /// A range of whole lines covers them without the last one's line ending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<[usize; 2]>,
}

/// A passage the reviewer approved, with its anchor placed in the version
/// shown.
///
/// The approval stands for as long as the lines of the passage are unchanged:
/// an anchor outdated in the latest version is of text that changed since it
/// was approved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub number: u32,
    pub author: String,
    pub created_at: DateTime<Utc>,
    pub anchor: AnchorView,

    /// The text approved, in the version it was approved in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
}

/// How far down a file the reviewer has read: through `line`, and no further.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadUntil {
    pub path: String,
    pub author: String,
    pub created_at: DateTime<Utc>,

    /// The version `line` is counted in.
    pub version: u32,

    /// The last line read.
    pub line: usize,

    /// The last line read as the version shown holds the file; absent when the
    /// file is absent from that version, or none of the lines read are left in
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projected: Option<Placed>,
}

/// What taking back an approval answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unapproved {
    pub review: String,

    /// The number of the approval taken back.
    pub approval: u32,
}

/// What forgetting how far a file was read answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unread {
    pub review: String,
    pub path: String,

    /// Whether the review said how far the file was read; `false` when there
    /// was nothing to forget.
    pub cleared: bool,
}

/// What the file endpoint answers: a file as one version holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileReply {
    pub review: String,
    pub version: u32,
    pub path: String,
    pub source: String,

    /// The file rendered, when asked for: Markdown as Markdown, and any other
    /// file as preformatted text.
    /// Every run of text in it carries the byte range of the source it came
    /// from, in `data-s` and `data-e`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,

    /// The headings of a file rendered as Markdown, in document order; none for
    /// any other file, or when `html` wasn't asked for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headings: Vec<Heading>,
}

/// A heading of a file rendered as Markdown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heading {
    /// 1 for a `#` heading, up to 6 for `######`.
    pub level: u8,

    /// The heading's text, without its markup.
    pub text: String,

    /// The `id` the heading carries in `html`, which a `#fragment` link names.
    pub anchor: String,
}

/// What changed in a review's files from one version to another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffView {
    pub review: String,
    pub from: u32,
    pub to: u32,

    /// The files that changed; the others are left out.
    pub files: Vec<FileDiff>,
}

/// How one file changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDiff {
    /// File path in the `to` version, or in the `from` version if the file was
    /// deleted.
    pub path: String,

    /// File path in the `from` version when the file was renamed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,

    pub change: Change,

    /// Whether either version is binary (non-UTF-8), leaving `diff`, `added`,
    /// and `removed` empty.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub binary: bool,

    /// The unified diff hunks, without file headers.
    pub diff: String,

    /// The half-open byte range, in the `to` version, of each line added or
    /// modified, without its line ending.
    #[serde(default)]
    pub added: Vec<[usize; 2]>,

    /// The byte offset, in the `to` version, where each run of removed lines
    /// was: the start of the line after them, or the end of the file.
    #[serde(default)]
    pub removed: Vec<usize>,
}

/// What withdrawing a draft did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Withdrawal {
    /// The comment: `R-1h4k2m9#2`.
    pub id: String,
    pub withdrawn: Draft,
}

/// What resolving a comment did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolved {
    /// The comment: `R-1h4k2m9#2`.
    pub id: String,
    pub outcome: Resolution,
}

/// What `POST /api/reviews/{id}/passes` answers: the pass as recorded, once its
/// turn has started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Started {
    pub review: String,

    #[serde(flatten)]
    pub pass: Pass,
}

/// Response body for `POST /api/reviews/{id}/delegations`, returned once the
/// turn starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegationStarted {
    pub review: String,

    #[serde(flatten)]
    pub delegation: Delegation,
}

/// Response body for `POST /api/reviews/{id}/automations`, and for `POST
/// /api/reviews/{id}/stop` when it ends an automated review: the automated
/// review as recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationReply {
    pub review: String,

    #[serde(flatten)]
    pub automation: Automation,
}

/// Response body for `POST /api/reviews/{id}/stop` when a stop signal is sent.
///
/// The final outcome is recorded once the turn exits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stopping {
    pub review: String,

    /// Kind of turn signaled to stop; defaults to [`RunKind::Pass`].
    #[serde(default)]
    pub kind: RunKind,

    /// Number of the pass or delegated review signaled to stop.
    pub number: u32,

    pub stopping: bool,
}

/// Response body for endorsing, referring, or dismissing proposals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settled {
    pub review: String,

    /// Comment numbers of endorsed proposals.
    #[serde(default)]
    pub endorsed: Vec<u32>,

    /// Comment numbers of referred proposals.
    #[serde(default)]
    pub referred: Vec<u32>,

    /// Comment numbers of dismissed proposals.
    #[serde(default)]
    pub dismissed: Vec<u32>,
}

/// What `POST /api/reviews/{id}/versions` answers: the version holding the
/// working tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recorded {
    pub review: String,
    pub version: u32,

    /// Whether the request recorded `version`; `false` when the working tree
    /// held what the latest version does already.
    pub recorded: bool,
}

/// The body of every error answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: String,
}

/// Whether a review takes changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Open,
    Closed,
}

/// Where a comment stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Proposed by a delegated review, awaiting the reviewer's answer.
    Proposed,
    /// Written by the reviewer (or an endorsed, referred, or shared proposal)
    /// and not yet sent to the assistant.
    Draft,
    /// Sent, and waiting on one side or the other.
    Open,
    /// Closed by the reviewer.
    Resolved,
    /// Proposed by a delegated review and dismissed by the reviewer without
    /// sharing.
    Dismissed,
}

/// Which side of a review wrote something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Reviewer,
    Assistant,
}

/// The assistant's disposition on a reviewer's comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Agrees, and makes the requested change.
    Accept,
    /// Agrees with the issue, and makes a different change.
    Amend,
    /// Makes no change, and says why.
    Decline,
    /// Agrees, but leaves the point for later, saying where it was tracked.
    Defer,
    /// Asks a question before changing anything.
    Ask,
    /// Answers the comment without making a change.
    Answered,
    /// Suggests a change for the reviewer to apply, without making it.
    Suggest,
    /// Leaves the point to the reviewer, which ends the automated review the
    /// pass belongs to.
    Escalate,
}

impl Verdict {
    /// Return whether a reply with this verdict modified files (`accept` and
    /// `amend`).
    #[must_use]
    pub fn changes(self) -> bool {
        match self {
            Self::Accept | Self::Amend => true,
            Self::Decline
            | Self::Defer
            | Self::Ask
            | Self::Answered
            | Self::Suggest
            | Self::Escalate => false,
        }
    }
}

/// How the turn of a pass ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The turn finished.
    Completed,

    /// The turn was stopped or aborted.
    Stopped,

    /// The host couldn't run the turn, or the turn failed.
    Failed,

    /// The process running the pass exited, or lost its host, before it learned
    /// how the turn ended.
    Interrupted,
}

/// What an edit or a withdrawal applied to: a draft comment, or a comment's
/// draft reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Draft {
    Comment,
    Reply,
}

/// What resolving a comment did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resolution {
    Resolved,
    AlreadyResolved,
}

/// How one file changed from one version to another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Added,
    Deleted,
    Modified,

    /// Moved to another path without content changes.
    Renamed,
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Open => "open",
            Self::Closed => "closed",
        })
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Proposed => "proposed",
            Self::Draft => "draft",
            Self::Open => "open",
            Self::Resolved => "resolved",
            Self::Dismissed => "dismissed",
        })
    }
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Accept => "accept",
            Self::Amend => "amend",
            Self::Decline => "decline",
            Self::Defer => "defer",
            Self::Ask => "ask",
            Self::Answered => "answered",
            Self::Suggest => "suggest",
            Self::Escalate => "escalate",
        })
    }
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Completed => "completed",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
        })
    }
}

#[cfg(test)]
#[path = "response_tests.rs"]
mod tests;
