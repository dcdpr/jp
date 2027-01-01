//! The text the commands print for a person at a terminal, laid out from the
//! records in `view`.

use chrono::{DateTime, SecondsFormat, Utc};
use jp_review_api::{
    AnchorView, Automation, AutomationRun, Change, Comment as CommentView, Counts,
    Delegation as DelegationView, Detail, DiffView, Ended as EndedView, Move as MoveView,
    Pass as PassView, Placed, Proposal as ProposalView, ReadUntil, Rename, Replaced,
    Reply as ReplyView, RunKind, Suggestion, Summary, Version, line_ending_notes,
};

use crate::{
    anchor::{Anchor, Target},
    model::{Comment, Reply},
    pass::Outcome,
    view::PassReport,
};

/// Column width for verdict labels in `jp review submit` output, matching the
/// longest verdict (`answered`).
const LABEL_WIDTH: usize = 8;

/// The maximum number of characters [`opening`] quotes of a passage.
const OPENING_CHARS: usize = 60;

/// A review's line in `jp review ls`.
pub(crate) fn row(summary: &Summary) -> String {
    let head = &summary.head;

    format!(
        "{}  {:<6}  {}  {}{}\n",
        head.id,
        head.status,
        head.created_at.format("%Y-%m-%d"),
        head.title,
        counts(&summary.comments)
    )
}

/// How many comments stand where, ` (1 draft, 2 open)`, or nothing when there
/// are none.
fn counts(counts: &Counts) -> String {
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
        return String::new();
    }

    format!(" ({})", parts.join(", "))
}

/// A review, the closing message of each of its passes, how each of its
/// automated reviews went, and its comments, as `jp review show` prints them.
pub(crate) fn detail(detail: &Detail) -> String {
    let head = &detail.head;
    let mut out = format!("# {}: {}\n\n", head.id, head.title);
    out.push_str(&format!("- **Status**: {}\n", head.status));
    out.push_str(&format!("- **Author**: {}\n", head.author));
    out.push_str(&format!("- **Files**: {}\n", head.files.join(", ")));
    if !detail.renames.is_empty() {
        out.push_str(&format!("- **Renamed**: {}\n", renames(&detail.renames)));
    }
    out.push_str(&format!("- **Versions**: {}\n", versions(&detail.versions)));
    out.push_str(&format!("- **Showing**: version {}\n", detail.version));
    if let Some(conversation) = &detail.conversation {
        out.push_str(&format!("- **Conversation**: {conversation}\n"));
    }
    if !detail.passes.is_empty() {
        out.push_str(&format!("- **Passes**: {}\n", passes(&detail.passes)));
    }
    if !detail.delegations.is_empty() {
        out.push_str(&format!(
            "- **Delegated reviews**: {}\n",
            delegations(&detail.delegations)
        ));
    }
    if !detail.automations.is_empty() {
        out.push_str(&format!(
            "- **Automated reviews**: {}\n",
            automations(&detail.automations)
        ));
    }

    for pass in &detail.passes {
        out.push_str(&closing(
            &format!("Pass {}", pass.number),
            pass.ended.as_ref(),
        ));
    }
    for delegation in &detail.delegations {
        out.push_str(&closing(
            &format!(
                "Delegated review {} ({})",
                delegation.number, delegation.profile
            ),
            delegation.ended.as_ref(),
        ));
    }
    for automation in &detail.automations {
        out.push_str(&automated(&head.id, automation));
    }
    out.push_str(&progress(detail));
    for view in &detail.comments {
        out.push('\n');
        out.push_str(&comment(view, detail.version));
    }

    out
}

/// Format recorded renames with their versions: `docs/old.md to docs/new.md in
/// version 5`.
fn renames(renames: &[Rename]) -> String {
    renames
        .iter()
        .map(|rename| {
            format!(
                "{} to {} in version {}",
                rename.from, rename.to, rename.version
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Each version's number, and its label if it has one: `1 (base), 2, 3`.
fn versions(versions: &[Version]) -> String {
    versions
        .iter()
        .map(|version| match &version.label {
            Some(label) => format!("{} ({label})", version.number),
            None => version.number.to_string(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Each pass's number and how it ended: `1 completed, 2 running`.
fn passes(passes: &[PassView]) -> String {
    passes
        .iter()
        .map(|pass| match &pass.ended {
            Some(ended) => format!("{} {}", pass.number, ended.outcome),
            None => format!("{} running", pass.number),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Each delegated review's number, profile, and how it ended: `1 rfd completed,
/// 2 security running`.
fn delegations(delegations: &[DelegationView]) -> String {
    delegations
        .iter()
        .map(|delegation| match &delegation.ended {
            Some(ended) => format!(
                "{} {} {}",
                delegation.number, delegation.profile, ended.outcome
            ),
            None => format!("{} {} running", delegation.number, delegation.profile),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Each automated review's number and how it ended: `1 nothing_proposed, 2
/// running`.
fn automations(automations: &[Automation]) -> String {
    automations
        .iter()
        .map(|automation| match &automation.ended {
            Some(ended) => format!("{} {}", automation.number, ended.reason),
            None => format!("{} running", automation.number),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// How an automated review of the review `id` went, under a heading naming it:
/// its settings, the runs of each round, and how it ended or what it waits for.
fn automated(id: &str, automation: &Automation) -> String {
    format!(
        "\n## Automated review {}\n\n{}{}{}",
        automation.number,
        automation_start(automation),
        rounds(automation),
        automation_state(id, automation)
    )
}

/// The settings an automated review runs with: `Automated review 1: up to 5
/// rounds, the assistant may escalate.`
pub(crate) fn automation_start(automation: &Automation) -> String {
    let escalate = if automation.escalate {
        "the assistant may escalate"
    } else {
        "the assistant may not escalate"
    };

    let rounds = match automation.max_rounds {
        1 => "1 round".to_owned(),
        max => format!("{max} rounds"),
    };

    format!(
        "Automated review {}: up to {rounds}, {escalate}.\n",
        automation.number
    )
}

/// The runs of each round an automated review started, a line per round: `Round
/// 1: delegated review 2, pass 3.`
fn rounds(automation: &Automation) -> String {
    let mut out = String::new();
    for round in 1..=automation.rounds() {
        let runs: Vec<String> = automation
            .runs
            .iter()
            .filter(|run| run.round == round)
            .map(AutomationRun::name)
            .collect();
        out.push_str(&format!("Round {round}: {}.\n", runs.join(", ")));
    }

    out
}

/// Where an automated review of the review `id` stands: how it ended and what
/// it changed ([`automation_end`]), or the run it waits to start.
fn automation_state(id: &str, automation: &Automation) -> String {
    if automation.ended.is_some() {
        return automation_end(id, automation);
    }

    match &automation.next {
        Some(next) => {
            let run = match next.kind {
                RunKind::Pass => "pass",
                RunKind::Delegation => "delegated review",
            };
            format!(
                "Round {}: its {run} starts at {}.\n",
                next.round,
                time(next.at)
            )
        }
        None => "Running.\n".to_owned(),
    }
}

/// How an automated review of the review `id` ended, and the versions it
/// changed the files between, with the command that shows the change; nothing
/// for one that runs.
pub(crate) fn automation_end(id: &str, automation: &Automation) -> String {
    let Some(summary) = automation.summary() else {
        return String::new();
    };
    let changed = match automation.span() {
        Some([from, to]) if from != to => {
            format!("Versions {from} to {to}: `jp review diff {id} --from {from} --to {to}`.\n")
        }
        Some(_) => "No file changed.\n".to_owned(),
        None => String::new(),
    };

    format!("{summary}\n{changed}")
}

/// What the model said last in a turn, under a heading naming the turn, `name`;
/// nothing for a turn that is running or left no closing message.
fn closing(name: &str, ended: Option<&EndedView>) -> String {
    let Some(ended) = ended else {
        return String::new();
    };
    let Some(answer) = ended
        .answer
        .as_deref()
        .map(str::trim)
        .filter(|answer| !answer.is_empty())
    else {
        return String::new();
    };

    format!("\n## {name} ({})\n\n{answer}\n", ended.outcome)
}

/// How far the reviewer has read each file, and the passages they approved,
/// each under its heading; nothing for a review that says neither.
fn progress(detail: &Detail) -> String {
    let mut out = String::new();
    if !detail.read_until.is_empty() {
        out.push_str("\n## Read so far\n\n");
    }
    for read in &detail.read_until {
        out.push_str(&format!("- {}\n", read_through(read, detail.version)));
    }
    if !detail.approvals.is_empty() {
        out.push_str("\n## Approved\n\n");
    }
    for approval in &detail.approvals {
        out.push_str(&format!(
            "- {}: {}\n",
            approval.number,
            place(&approval.anchor, detail.version)
        ));
    }

    out
}

/// How far a file was read, as it reads in version `shown`: `docs/a.md through
/// line 42`.
///
/// A version holding none of the lines read names the line as it was counted.
pub(crate) fn read_through(read: &ReadUntil, shown: u32) -> String {
    match read
        .projected
        .as_ref()
        .and_then(|placed| placed.range.as_ref())
    {
        Some(line) => format!("{} through line {line}", read.path),
        None => format!(
            "{} through line {} in version {}, of which version {shown} holds nothing",
            read.path, read.line, read.version
        ),
    }
}

/// Format the provenance line for a delegated proposal, including the target
/// thread (when it is a proposed reply) and the reviewer's answer.
fn proposal_line(proposal: &ProposalView, reply_to: Option<u32>) -> String {
    let answered = match (
        proposal.endorsed_at,
        proposal.referred_at,
        proposal.dismissed_at,
        proposal.shared,
    ) {
        (Some(_), ..) => ", endorsed by the reviewer".to_owned(),
        (None, Some(_), ..) => referred(proposal),
        (None, None, Some(_), true) => {
            ", dismissed by the reviewer and shared with the assistant".to_owned()
        }
        (None, None, Some(_), false) => ", dismissed by the reviewer".to_owned(),
        (None, None, None, _) => String::new(),
    };
    let reply_in = reply_to.map_or_else(String::new, |thread| format!(" as a reply in #{thread}"));

    format!(
        "Proposed by {} in delegated review {}{reply_in}{answered}\n",
        proposal.profile, proposal.delegation
    )
}

/// Who referred `proposal` to the assistant, and whether the assistant may edit
/// files for it.
fn referred(proposal: &ProposalView) -> String {
    match (proposal.automation, proposal.edit) {
        (Some(number), _) => format!(
            ", referred by automated review {number} to the assistant, unread by the reviewer"
        ),
        (None, true) => {
            ", referred by the reviewer to the assistant, with edits allowed".to_owned()
        }
        (None, false) => ", referred by the reviewer to the assistant".to_owned(),
    }
}

/// A comment, its anchor placed in version `shown`.
pub(crate) fn comment(view: &CommentView, shown: u32) -> String {
    let kind = if view.suggestion.is_some() {
        " suggestion"
    } else if view.question {
        " question"
    } else {
        ""
    };
    let mut out = format!("## {} ({}{kind})\n\n", view.id, view.status);
    out.push_str(&format!(
        "On {}, by {}, {}\n",
        place(&view.anchor, shown),
        view.author,
        time(view.created_at)
    ));
    if let Some(proposal) = &view.proposal {
        out.push_str(&proposal_line(proposal, view.reply_to));
    }

    out.push_str(&excerpt(view));
    if !view.body.is_empty() {
        out.push_str(&format!("\n{}\n", view.body));
    }
    // Interleave recorded moves at the reply count where each move occurred.
    let moved_after = |after: usize| {
        view.moves
            .iter()
            .filter(move |entry| entry.after == after)
            .map(moved)
    };
    for (index, sent) in view.replies.iter().enumerate() {
        out.extend(moved_after(index));
        out.push_str(&reply(sent, "", shown));
    }
    out.extend(moved_after(view.replies.len()));
    if let Some(draft) = &view.draft_reply {
        out.push_str(&reply(draft, "Draft reply from ", shown));
    }
    if let Some(at) = view.resolved_at {
        out.push_str(&format!("\nResolved {}.\n", time(at)));
    }

    out
}

/// The text a comment's range covers, quoted, or as the diff its suggestion
/// makes; nothing for a comment on no range.
pub(crate) fn excerpt(view: &CommentView) -> String {
    match (view.excerpt.as_deref(), view.suggestion.as_deref()) {
        (Some(excerpt), Some(replacement)) => {
            format!("\n```diff\n{}```\n", changed(excerpt, replacement))
        }
        (Some(excerpt), None) if !excerpt.is_empty() => format!("\n{}", quote(excerpt)),
        _ => String::new(),
    }
}

/// Format where a comment is anchored in version `shown`.
///
/// Outdated anchors include the original version, the first version where the
/// text changed, and either the replacement lines in `shown` or a note that the
/// text was removed.
pub(crate) fn place(view: &AnchorView, shown: u32) -> String {
    let written = view.version;
    let since = view.resolved.as_ref().map_or_else(
        || format!("in version {shown}"),
        |last| format!("since version {}", last.version + 1),
    );

    match (&view.path, &view.range, &view.projected) {
        (None, ..) => "the review".to_owned(),
        (Some(path), None, Some(_)) => path.clone(),
        (Some(path), None, None) => format!("{path} in version {written}, absent {since}"),
        (
            Some(path),
            Some(_),
            Some(Placed {
                range: Some(range), ..
            }),
        ) => format!("{path}:{range}"),
        (Some(path), Some(range), _) => {
            let successor = match view.replaced.as_ref() {
                Some(Replaced {
                    range: Some(lines), ..
                }) => format!(", replaced by {path}:{lines}"),
                Some(Replaced { range: None, .. }) => ", its text removed".to_owned(),
                None => String::new(),
            };
            format!("{path}:{range} in version {written}, outdated {since}{successor}")
        }
    }
}

/// `text` as a Markdown quote, one `> ` line per line.
fn quote(text: &str) -> String {
    text.lines()
        .map(|line| {
            if line.is_empty() {
                ">\n".to_owned()
            } else {
                format!("> {line}\n")
            }
        })
        .collect()
}

/// Format a suggestion as diff lines (removed, added, and any line-ending
/// notes).
fn changed(excerpt: &str, replacement: &str) -> String {
    let removed = excerpt.lines().map(|line| format!("-{line}\n"));
    let added = replacement.lines().map(|line| format!("+{line}\n"));
    let notes = line_ending_notes(excerpt, replacement)
        .into_iter()
        .map(|note| format!("{note}\n"));

    removed.chain(added).chain(notes).collect()
}

/// Format a recorded move entry for a comment thread.
pub(crate) fn moved(entry: &MoveView) -> String {
    format!(
        "\nMoved here from {}:{} in version {} by {}, {}.\n",
        entry.path,
        entry.range,
        entry.version,
        entry.author,
        time(entry.created_at)
    )
}

/// Render a reply under a comment with `lead` before the author name.
///
/// Includes the delegation ID for proposed replies and quotes any referenced
/// passage projected onto version `shown`.
fn reply(reply: &ReplyView, lead: &str, shown: u32) -> String {
    let verdict = reply
        .verdict
        .map_or_else(String::new, |verdict| format!(", {verdict}"));
    let proposed = reply
        .proposal
        .as_ref()
        .map_or_else(String::new, |proposal| {
            format!(", from delegated review {}", proposal.delegation)
        });

    let reference = reply.reference.as_ref().map_or_else(String::new, |site| {
        let text = site.excerpt.as_deref().map_or_else(String::new, quote);
        format!("\nRefers to {}:\n\n{text}", place(&site.anchor, shown))
    });
    let suggestion = reply
        .suggestion
        .as_ref()
        .map_or_else(String::new, |made| suggested(made, shown));

    format!(
        "\n### {lead}{}{verdict}{proposed}, {}\n\n{}\n{reference}{suggestion}",
        reply.author,
        time(reply.created_at),
        reply.body
    )
}

/// Render a reply's suggestion block (target location, status, and diff).
fn suggested(suggestion: &Suggestion, shown: u32) -> String {
    let status = match (suggestion.applied_at, suggestion.rejected_at) {
        (Some(at), _) => format!(", applied {}", time(at)),
        (None, Some(at)) => format!(", rejected {}", time(at)),
        (None, None) if suggestion.pending => ", waiting for the reviewer".to_owned(),
        (None, None) => String::new(),
    };

    format!(
        "\nSuggests for {}{status}:\n\n```diff\n{}```\n",
        place(&suggestion.anchor, shown),
        changed(
            suggestion.excerpt.as_deref().unwrap_or_default(),
            &suggestion.replacement
        )
    )
}

fn time(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// `count` with the noun that fits it: `1 file`, `2 files`.
pub(crate) fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// The line `jp review submit` prints for the assistant's reply to comment
/// `number`: `#2  decline   The longer wording names the failure case.`
pub(crate) fn reply_line(number: u32, reply: &Reply) -> String {
    let label = reply
        .verdict
        .map_or_else(|| "reply".to_owned(), |verdict| verdict.to_string());

    format!(
        "#{number}  {label:<LABEL_WIDTH$}  {}\n",
        first_line(&reply.body)
    )
}

/// The line `jp review submit` prints for a comment the assistant opened: `#4
/// opened   docs/a.md:12: The heading skips a level.`
pub(crate) fn opened_line(comment: &Comment) -> String {
    format!(
        "#{}  {:<LABEL_WIDTH$}  {}: {}\n",
        comment.number,
        "opened",
        written(&comment.content.anchor),
        first_line(&comment.content.body)
    )
}

/// The line `jp review delegate` prints for a proposal: `#4  proposed
/// docs/a.md:12: The heading skips a level.`
pub(crate) fn proposed_line(comment: &Comment) -> String {
    let kind = if comment.content.suggestion.is_some() {
        ", suggestion"
    } else {
        ""
    };

    format!(
        "#{}  {:<LABEL_WIDTH$}  {}{kind}: {}\n",
        comment.number,
        "proposed",
        written(&comment.content.anchor),
        first_line(&comment.content.body)
    )
}

/// What an anchor is on, as it was written: `the review`, `docs/a.md`, or
/// `docs/a.md:3:1-3:6`.
pub(crate) fn written(anchor: &Anchor) -> String {
    match &anchor.target {
        Target::Review => "the review".to_owned(),
        Target::File(path) => path.clone(),
        Target::Range(path, range) => format!("{path}:{range}"),
    }
}

/// How `text` opens, to tell a passage by: its first line that holds something,
/// truncated to [`OPENING_CHARS`] characters, with `…` after a truncated one.
pub(crate) fn opening(text: &str) -> String {
    let line = first_line(text);
    if line.chars().count() <= OPENING_CHARS {
        return line.to_owned();
    }

    let mut opening: String = line.chars().take(OPENING_CHARS).collect();
    opening.push('…');
    opening
}

/// The first line of `text` that holds something, trimmed.
fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
}

/// What `jp review submit` prints once the pass has ended: that it was stopped,
/// the version holding the assistant's edits, and the comments the assistant
/// left unanswered.
///
/// A failure is reported as the command's error instead.
pub(crate) fn pass_end(report: &PassReport<'_>) -> String {
    let pass = report.pass;
    let mut out = String::new();
    if pass
        .ended
        .as_ref()
        .is_some_and(|ended| ended.outcome == Outcome::Stopped)
    {
        out.push_str(&format!("Pass {} stopped.\n", pass.number));
    }

    let end = pass.ended.as_ref().and_then(|ended| ended.version);
    match end {
        Some(version) if !report.changed.is_empty() => out.push_str(&format!(
            "Version {version}: {} changed.\n",
            counted(report.changed.len(), "file", "files")
        )),
        _ => out.push_str("No file changed.\n"),
    }

    if !report.unanswered.is_empty() {
        let numbers: Vec<String> = report
            .unanswered
            .iter()
            .map(|comment| format!("#{}", comment.number))
            .collect();
        let them = if numbers.len() == 1 { "it" } else { "them" };
        out.push_str(&format!(
            "No reply to {}; the next submit sends {them} again.\n",
            numbers.join(", ")
        ));
    }

    out
}

/// Format a [`DiffView`] as a unified diff per file, prefixing paths with `vN/`
/// (or `/dev/null` for added and deleted files).
///
/// Renamed files show the old path on the `---` line (with no hunks for a pure
/// rename).
/// Binary files render as a single `Binary files ... differ` line.
pub(crate) fn diff(view: &DiffView) -> String {
    let mut out = String::new();
    for file in &view.files {
        let before = file.from.as_ref().unwrap_or(&file.path);
        let old = match file.change {
            Change::Added => "/dev/null".to_owned(),
            Change::Deleted | Change::Modified | Change::Renamed => {
                format!("v{}/{before}", view.from)
            }
        };
        let new = match file.change {
            Change::Deleted => "/dev/null".to_owned(),
            Change::Added | Change::Modified | Change::Renamed => {
                format!("v{}/{}", view.to, file.path)
            }
        };
        if file.binary {
            out.push_str(&format!("Binary files {old} and {new} differ\n"));
        } else {
            out.push_str(&format!("--- {old}\n+++ {new}\n{}", file.diff));
        }
    }

    out
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
