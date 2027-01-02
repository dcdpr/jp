//! The words the UI shows for what the API answers.

use chrono::{DateTime, Utc};
use jp_review_api::{
    Automation, Counts, Delegation, Ended, Move, Pass, Proposal, Replaced, Role, RunKind, Running,
    Suggestion, UpcomingRun, Version, line_ending_notes,
};

use crate::{lines::Lines, route::Showing};

/// What a line of a diff is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    /// A hunk header: `@@ -40,3 +40,3 @@`.
    Hunk,
    Added,
    Removed,
    Context,

    /// A diff note attached to the preceding lines, such as `\ No newline at
    /// end of file`.
    Note,
}

impl Line {
    /// The classes a diff line of this kind is styled with.
    #[must_use]
    pub fn class(self) -> &'static str {
        match self {
            Self::Hunk | Self::Note => "px-3 text-muted",
            Self::Added => "bg-added/15 px-3 text-added",
            Self::Removed => "px-3 text-removed",
            Self::Context => "px-3",
        }
    }
}

/// Each line of the unified diff hunks `diff`, and what it is.
#[must_use]
pub fn diff_lines(diff: &str) -> Vec<(Line, &str)> {
    diff.lines()
        .map(|line| {
            let kind = match line.as_bytes().first() {
                Some(b'@') if line.starts_with("@@") => Line::Hunk,
                Some(b'+') => Line::Added,
                Some(b'-') => Line::Removed,
                Some(b'\\') => Line::Note,
                _ => Line::Context,
            };
            (kind, line)
        })
        .collect()
}

/// Format a suggestion as diff lines (removed, added, and any line-ending
/// notes).
#[must_use]
pub fn suggestion(excerpt: &str, replacement: &str) -> Vec<(Line, String)> {
    let removed = excerpt
        .lines()
        .map(|line| (Line::Removed, format!("-{line}")));
    let added = replacement
        .lines()
        .map(|line| (Line::Added, format!("+{line}")));
    let notes = line_ending_notes(excerpt, replacement)
        .into_iter()
        .map(|note| (Line::Note, note));

    removed.chain(added).chain(notes).collect()
}

/// How many comments stand where: `1 draft, 2 open`; `no comments` when there
/// are none.
#[must_use]
pub fn counts(counts: &Counts) -> String {
    let parts: Vec<String> = [
        (counts.proposed, "proposed"),
        (counts.draft, "draft"),
        (counts.open, "open"),
        (counts.resolved, "resolved"),
        (counts.dismissed, "dismissed"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, status)| format!("{count} {status}"))
    .collect();

    if parts.is_empty() {
        return "no comments".to_owned();
    }

    parts.join(", ")
}

/// A version as a picker lists it: `Version 2`, `Version 1 (base)`, or `Version
/// 3 (latest)` for the `latest` one.
#[must_use]
pub fn version(version: &Version, latest: bool) -> String {
    let notes: Vec<&str> = [version.label.as_deref(), latest.then_some("latest")]
        .into_iter()
        .flatten()
        .collect();
    if notes.is_empty() {
        return format!("Version {}", version.number);
    }

    format!("Version {} ({})", version.number, notes.join(", "))
}

/// What the page shows of a file, as the header says it, in full and for a
/// narrow screen: `Version 3` and `v3`, where `latest` is the latest version's
/// number.
#[must_use]
pub fn showing(showing: Showing, latest: u32) -> (String, String) {
    match showing {
        Showing::Latest => (format!("Version {latest}"), format!("v{latest}")),
        Showing::Version(version) => (format!("Version {version}"), format!("v{version}")),
        Showing::Pass(pass) => (format!("Pass {pass} changes"), format!("Pass {pass}")),
        Showing::Compare => ("Compare versions".to_owned(), "Compare".to_owned()),
        Showing::Automation { number, .. } => (
            format!("Automated review {number} changes"),
            format!("Auto {number}"),
        ),
    }
}

/// A count of comments: `1 comment`, `3 comments`.
#[must_use]
pub fn comments(count: usize) -> String {
    if count == 1 {
        return "1 comment".to_owned();
    }

    format!("{count} comments")
}

/// The button that sends the `pending` comments to the assistant, in full and
/// for a narrow screen: `Send 2 comments` and `Send 2`, or `Send` when none
/// wait, which sends a message alone.
#[must_use]
pub fn send(pending: usize) -> (String, String) {
    if pending == 0 {
        return ("Send".to_owned(), "Send".to_owned());
    }

    (
        format!("Send {}", comments(pending)),
        format!("Send {pending}"),
    )
}

/// A file of the review where the file shown is picked: `docs/a.md`, or
/// `docs/a.md (2 unresolved)`.
#[must_use]
pub fn file(path: &str, unresolved: usize) -> String {
    if unresolved == 0 {
        return path.to_owned();
    }

    format!("{path} ({unresolved} unresolved)")
}

/// The switch between listing resolved comments and not: `Show 2 resolved`, or
/// `Hide resolved` while they are `shown`.
#[must_use]
pub fn resolved(count: usize, shown: bool) -> String {
    if shown {
        return "Hide resolved".to_owned();
    }

    format!("Show {count} resolved")
}

/// Format when and how an outdated comment's anchored text changed: `"Changed
/// in pass 2"`, `"Removed in pass 2"`, or `"Changed in version 3"` for an edit
/// recorded outside a pass turn.
#[must_use]
pub fn changed(replaced: &Replaced) -> String {
    let how = if replaced.range.is_some() {
        "Changed"
    } else {
        "Removed"
    };

    match replaced.pass {
        Some(pass) => format!("{how} in pass {pass}"),
        None => format!("{how} in version {}", replaced.version),
    }
}

/// Format a cross-file change label for a reply: `"Changed in docs/b.md, line
/// 3"`, `"Changed in docs/b.md, lines 3-5"`, or `"Changed in docs/b.md"` when
/// `range` is `None`.
///
/// `range` uses anchor range syntax (`"3"`, `"3-5"`, or `"3:21-5:4"`).
#[must_use]
pub fn change_at(path: &str, range: Option<&str>) -> String {
    format!("Changed in {}", passage(path, range))
}

/// Format the label for a passage referenced by a reply: `"Refers to docs/b.md,
/// line 3"`, or `"Refers to docs/b.md"` when `range` is `None`.
#[must_use]
pub fn refers_to(path: &str, range: Option<&str>) -> String {
    format!("Refers to {}", passage(path, range))
}

/// Format the label for the passage a reply's suggestion replaces: `"Suggested
/// for docs/b.md, line 3"`.
#[must_use]
pub fn suggested_for(path: &str, range: Option<&str>) -> String {
    format!("Suggested for {}", passage(path, range))
}

/// Format the resolution status of an assistant suggestion: `"Applied
/// 2026-11-17 10:04 UTC."`, `"Rejected 2026-11-17 10:04 UTC."`, or whether it
/// is still pending.
#[must_use]
pub fn suggested(suggestion: &Suggestion) -> String {
    match (suggestion.applied_at, suggestion.rejected_at) {
        (Some(at), _) => format!("Applied {}.", time(at)),
        (None, Some(at)) => format!("Rejected {}.", time(at)),
        (None, None) if suggestion.pending => "Waiting for you to apply or reject it.".to_owned(),
        (None, None) => "No longer waiting for an answer.".to_owned(),
    }
}

/// Format `path` with the line bounds parsed by [`Lines::from_range`] (for
/// example, `"docs/b.md, lines 3-5"`).
fn passage(path: &str, range: Option<&str>) -> String {
    match range.and_then(Lines::from_range) {
        Some(Lines { first, last }) if first == last => format!("{path}, line {first}"),
        Some(Lines { first, last }) => format!("{path}, lines {first}-{last}"),
        None => path.to_owned(),
    }
}

/// Format the header badge naming the conversation a review's passes run in.
#[must_use]
pub fn conversation(conversation: &str) -> String {
    format!("Passes run in {conversation}")
}

/// The pass or delegated review running on a review, as its header says it.
#[must_use]
pub fn running(running: &Running) -> String {
    let name = match running.kind {
        RunKind::Pass => format!("Pass {}", running.number),
        RunKind::Delegation => format!("Delegated review {}", running.number),
    };
    if running.stoppable {
        return format!("{name} running");
    }

    format!("{name} running in another process")
}

/// Format the countdown label for an upcoming automated review run in wide and
/// compact forms (e.g. `Pass 3 starts in 5s` and `Pass 3 in 5s`).
#[must_use]
pub fn upcoming(next: &UpcomingRun) -> (String, String) {
    let (wide, narrow) = match next.kind {
        RunKind::Pass => ("Pass", "Pass"),
        RunKind::Delegation => ("Delegated review", "Review"),
    };
    let (number, secs) = (next.number, next.in_secs);

    (
        format!("{wide} {number} starts in {secs}s"),
        format!("{narrow} {number} in {secs}s"),
    )
}

/// Format the status or completion summary for an automated review.
#[must_use]
pub fn automation(automation: &Automation) -> String {
    if let Some(summary) = automation.summary() {
        return summary;
    }

    if automation.ending.is_some() {
        return format!(
            "Automated review {} will end when the current run finishes: you changed the review.",
            automation.number
        );
    }

    match automation.rounds() {
        0 => format!("Automated review {} is starting.", automation.number),
        round => format!(
            "Automated review {} is in round {round} of at most {}.",
            automation.number, automation.max_rounds
        ),
    }
}

/// Note explaining that `count` pending proposals will also be referred when
/// the automated review starts.
#[must_use]
pub fn automation_includes_proposals(count: usize) -> String {
    if count == 1 {
        return "The waiting proposal will also be referred.".to_owned();
    }

    format!("All {count} waiting proposals will also be referred.")
}

/// How many proposals the comments list waits on the reader: `1 proposal
/// waiting`, `3 proposals waiting`.
#[must_use]
pub fn waiting(count: usize) -> String {
    if count == 1 {
        return "1 proposal waiting".to_owned();
    }

    format!("{count} proposals waiting")
}

/// The opening of a comment's Markdown `body`, which a folded card shows: its
/// text with whitespace collapsed to single spaces, truncated to `max`
/// characters with `…` after it when longer.
#[must_use]
pub fn opening(body: &str, max: usize) -> String {
    let collapsed = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max {
        return collapsed;
    }

    let mut opening: String = collapsed.chars().take(max).collect();
    opening.truncate(opening.trim_end().len());
    opening.push('…');
    opening
}

/// How many replies a folded card holds: `1 reply`, `3 replies`.
#[must_use]
pub fn replies(count: usize) -> String {
    if count == 1 {
        return "1 reply".to_owned();
    }

    format!("{count} replies")
}

/// Format the disabled Send button label when `count` proposals are pending,
/// returning the full and compact forms (`3 proposals to answer` and `3 to
/// answer`).
#[must_use]
pub fn proposals_waiting(count: usize) -> (String, String) {
    let proposals = if count == 1 {
        "1 proposal".to_owned()
    } else {
        format!("{count} proposals")
    };

    (
        format!("{proposals} to answer"),
        format!("{count} to answer"),
    )
}

/// Where a delegated review's comment or reply came from, and how the reviewer
/// answered it: `From delegated review 1, endorsed by you`, or, for a proposal
/// replying in the thread of comment `reply_to`, `Reply in #4 from delegated
/// review 1, waiting for your answer`.
#[must_use]
pub fn proposed(proposal: &Proposal, reply_to: Option<u32>) -> String {
    let from = match reply_to {
        Some(thread) => format!(
            "Reply in #{thread} from delegated review {}",
            proposal.delegation
        ),
        None => format!("From delegated review {}", proposal.delegation),
    };

    let answered = match (
        proposal.endorsed_at,
        proposal.referred_at,
        proposal.dismissed_at,
        proposal.shared,
    ) {
        (Some(_), ..) => "endorsed by you".to_owned(),
        (None, Some(_), ..) => referred_status(proposal),
        (None, None, Some(_), true) => "dismissed by you and shown to the assistant".to_owned(),
        (None, None, Some(_), false) => "dismissed by you".to_owned(),
        (None, None, None, _) => "waiting for your answer".to_owned(),
    };

    format!("{from}, {answered}")
}

/// Format the referrer and edit permission clause for a referred proposal.
fn referred_status(proposal: &Proposal) -> String {
    match (proposal.automation, proposal.edit) {
        (Some(number), _) => {
            format!("referred by automated review {number} to the assistant, unanswered by you")
        }
        (None, true) => "referred by you to the assistant, with edits allowed".to_owned(),
        (None, false) => "referred by you to the assistant".to_owned(),
    }
}

/// How a delegated review ended: `Delegated review 1 (RFD review) completed`;
/// `running` for one that hasn't.
#[must_use]
pub fn delegation(delegation: &Delegation, label: &str) -> String {
    let outcome = delegation
        .ended
        .as_ref()
        .map_or_else(|| "running".to_owned(), |ended| ended.outcome.to_string());

    format!("Delegated review {} ({label}) {outcome}", delegation.number)
}

/// How a pass ended: `Pass 2 completed`; `Pass 2 running` for one that hasn't.
#[must_use]
pub fn pass(pass: &Pass) -> String {
    match &pass.ended {
        Some(Ended { outcome, .. }) => format!("Pass {} {outcome}", pass.number),
        None => format!("Pass {} running", pass.number),
    }
}

/// Format a move entry for a comment thread (for example, `Moved here from
/// a.md:2 in version 1, 2026-11-17 10:04 UTC.`).
#[must_use]
pub fn moved(entry: &Move) -> String {
    let by = match entry.role {
        Role::Reviewer => "",
        Role::Assistant => " by the assistant",
    };

    format!(
        "Moved here{by} from {}:{} in version {}, {}.",
        entry.path,
        entry.range,
        entry.version,
        time(entry.created_at)
    )
}

/// When something happened, to the minute: `2026-11-17 10:04 UTC`.
#[must_use]
pub fn time(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%d %H:%M UTC").to_string()
}

/// The note that lines changed without rendered text: `2 changed lines not
/// shown`.
#[must_use]
pub fn hidden(count: usize) -> String {
    if count == 1 {
        return "1 changed line not shown".to_owned();
    }

    format!("{count} changed lines not shown")
}

/// Format the read-until divider label for `line`: `"Read until line 42"`, or
/// `"Read until line 42, within the block above"` when `within` is `true`
/// (indicating the block above extends past `line`).
#[must_use]
pub fn read_until(line: &str, within: bool) -> String {
    if within {
        return format!("Read until line {line}, within the block above");
    }

    format!("Read until line {line}")
}

/// That `count` passages the reviewer approved changed since: `1 passage
/// changed since you approved it`.
#[must_use]
pub fn changed_since(count: usize) -> String {
    if count == 1 {
        return "1 passage changed since you approved it".to_owned();
    }

    format!("{count} passages changed since you approved them")
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
