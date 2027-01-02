//! Prompt formatting for review passes.
//!
//! A pass prompt opens with `# Review R-1h4k2m9, pass 1` and the reviewer's
//! optional pass message.
//! The first pass in a conversation includes the full numbered text of each
//! tracked file under `## <path> (version <N>)`.
//! Subsequent passes in the same conversation include a unified diff under `##
//! Changes since pass <M> was sent` against the version the latest pass whose
//! turn completed or stopped was sent with, so each file's full text is sent
//! only once.
//! The diff includes the assistant's own edits from that pass, because edits
//! made outside the turn while it ran can't be told apart from them.
//! A message carrying a diff lists tracked files renamed since the diff's base
//! version under `## Renamed files`.
//!
//! Under `## Your suggestions`, a pass lists assistant suggestions that the
//! reviewer applied or rejected since the last pass that ran a turn.
//! Because applying or rejecting resolves the comment, the pass does not resend
//! those threads.
//!
//! Under `## Read so far` and `## Approved`, every pass says how far the
//! reviewer has read each file and which passages they approved, as the pass's
//! starting version holds them.
//! An approved passage that changed since is left out: the approval was of the
//! text as it stood.
//!
//! Under `## Comments`, each submitted comment is rendered with its anchor in
//! the pass's starting version (e.g. `### R-1h4k2m9#1 at docs/a.md:3:1-3:6`),
//! the quoted excerpt or suggestion diff from its anchored version, and any
//! comment body or replies added by the reviewer since the assistant last
//! replied.
//!
//! Comments moved by the reviewer since the previous pass include a move note
//! (`Moved here from docs/a.md:12 in version 4 by ...`), including moves made
//! while an earlier pass was running.
//!
//! A comment a delegated review proposed says so in its heading, in a pass's
//! message and a delegated review's alike, with the reviewer's answer: `, by
//! rfd's delegated review, endorsed by the reviewer`.
//! Referred comments state who referred them: either the reviewer or `automated
//! review 1, unanswered by the reviewer`.
//! A pass inserts [`REFERRED_INSTRUCTION`] under each referred comment or reply
//! until the assistant answers it, or [`REFERRED_EDIT_INSTRUCTION`] when the
//! referral allows edits.
//!
//! Runs started by an automated review include a `## Automated review` section
//! ([`automated_section`]) stating the round number, that the reviewer does not
//! read between rounds, whether `escalate` is enabled, and the remaining round
//! count when three or fewer rounds remain.
//!
//! A delegated review's message ([`delegation_message`]) opens with `# Review
//! R-1h4k2m9, delegated review 1 (rfd)`.
//! The first run in a delegate's conversation carries the files whole; a later
//! run carries what changed since that conversation's last run, and what became
//! of its earlier proposals.
//! Every run carries every comment with its whole thread, as it reads now.

use std::collections::BTreeSet;

use jp_review_api::{Comment as CommentView, Proposal as ProposalView, RunKind};

use crate::{
    delegation::{Delegation, Proposal},
    id::ReviewId,
    model::{Comment, FileEntry, Review, Role, Status},
    pass::{Carry, Pass},
    render,
    text::Text,
    view::{self, Texts},
};

/// Instruction included under a referred comment or reply until the assistant
/// answers it.
///
/// Embedded directly in the pass message so it reaches the assistant even when
/// the workspace's `review.toml` has no instructions for referred comments.
const REFERRED_INSTRUCTION: &str = "The reviewer has not judged this finding and does not stand \
                                    behind it. Evaluate it and reply with what you find; do not \
                                    edit files for it until the reviewer asks for the change.";

/// Instruction included under a comment or reply referred with edits allowed
/// until the assistant answers it.
///
/// Embedded directly in the pass message because the workspace `review.toml`
/// may be an older copy that forbids editing files for all referred comments.
const REFERRED_EDIT_INSTRUCTION: &str = "The reviewer has not judged this finding and does not \
                                         stand behind it. Judge it on its merits: when it holds, \
                                         edit the files for it and reply with the appropriate \
                                         verdict; otherwise, decline and explain why.";

/// Threshold of remaining rounds at which the prompt begins displaying a
/// countdown.
const MAX_COUNTDOWN_ROUNDS: u32 = 3;

/// The review a message is about, and the version it shows the files in.
struct Scope<'a> {
    id: ReviewId,
    review: &'a Review,
    version: u32,
    texts: &'a Texts,
}

/// What a pass message is made of.
pub(crate) struct Prompt<'a> {
    pub id: ReviewId,
    pub review: &'a Review,
    pub pass: &'a Pass,

    /// What the message carries of the files.
    pub carry: Carry,

    /// Every blob [`blobs`] names.
    pub texts: &'a Texts,
}

/// The blobs [`message`] reads for `pass` of `review`, carrying `carry`.
pub(crate) fn blobs<'a>(review: &'a Review, pass: &Pass, carry: Carry) -> BTreeSet<&'a str> {
    let files = match carry {
        Carry::Files => file_blobs(review, pass.version),
        Carry::Changes { version, .. } => view::change_blobs(review, [version, pass.version]),
    };
    let comments = pass
        .comments
        .iter()
        .filter_map(|number| review.comment(*number).ok())
        .flat_map(|comment| view::blobs_of(review, comment, pass.version));

    files
        .into_iter()
        .chain(comments)
        .chain(view::progress_blobs(review, pass.version))
        .collect()
}

/// Return the text blob hashes for all files listed in `version`.
fn file_blobs(review: &Review, version: u32) -> BTreeSet<&str> {
    review
        .files(version)
        .into_iter()
        .filter_map(|path| review.blob(version, path))
        .collect()
}

/// The message `prompt` describes.
pub(crate) fn message(prompt: &Prompt<'_>) -> String {
    let scope = prompt.scope();
    let mut out = format!("# Review {}, pass {}\n", prompt.id, prompt.pass.number);
    if let Some(message) = &prompt.pass.message {
        out.push_str(&format!("\n{message}\n"));
    }
    out.push_str(&automated_section(
        prompt.review,
        RunKind::Pass,
        prompt.pass.number,
    ));

    match prompt.carry {
        Carry::Files => out.push_str(&files(&scope)),
        Carry::Changes { pass, version } => {
            out.push_str(&renamed(&scope, version));
            out.push_str(&changes(
                &scope,
                version,
                &format!("Changes since pass {pass} was sent"),
                "This includes your own edits from that pass.",
            ));
        }
    }
    out.push_str(&suggestions(prompt));
    out.push_str(&read_so_far(&scope));
    out.push_str(&approved(&scope));

    let comments: Vec<&Comment> = prompt
        .pass
        .comments
        .iter()
        .filter_map(|number| prompt.review.comment(*number).ok())
        .collect();
    if !comments.is_empty() {
        out.push_str("\n## Comments\n");
    }
    for found in comments {
        out.push_str(&comment(prompt, found));
    }

    out
}

impl Prompt<'_> {
    fn scope(&self) -> Scope<'_> {
        Scope {
            id: self.id,
            review: self.review,
            version: self.pass.version,
            texts: self.texts,
        }
    }
}

/// Render the `## Your suggestions` section for suggestions reported in this
/// pass, or an empty string if none.
fn suggestions(prompt: &Prompt<'_>) -> String {
    let mut lines = String::new();
    for comment in &prompt.review.comments {
        for suggestion in comment.suggestions_told_in(prompt.pass.number) {
            let outcome = if suggestion.applied_at.is_some() {
                "applied"
            } else {
                "rejected"
            };
            lines.push_str(&format!("- {}#{}: {outcome}\n", prompt.id, comment.number));
        }
    }
    if lines.is_empty() {
        return String::new();
    }

    format!(
        "\n## Your suggestions\n\nThe reviewer acted on your suggestions. Applied suggestions are \
         in the files as you wrote them, and rejected suggestions left the files unchanged; each \
         resolved its comment.\n\n{lines}"
    )
}

/// Render each file in the scope version: numbered text for text files, or a
/// header alone for absent and binary files.
fn files(scope: &Scope<'_>) -> String {
    let version = scope.version;
    let mut out = String::new();
    for path in scope.review.files(version) {
        let binary = scope
            .review
            .entry(version, path)
            .is_some_and(FileEntry::is_binary);
        match view::text_at(scope.review, version, path, scope.texts) {
            Some(text) => out.push_str(&format!(
                "\n## {path} (version {version})\n\n```\n{}```\n",
                numbered(text)
            )),
            None if binary => {
                out.push_str(&format!("\n## {path} (version {version}, binary)\n"));
            }
            None => out.push_str(&format!("\n## {path} (absent from version {version})\n")),
        }
    }

    out
}

/// Format the `## Renamed files` section for renames recorded after `since`
/// through `scope.version`, or an empty string if none occurred.
fn renamed(scope: &Scope<'_>, since: u32) -> String {
    let mut lines = String::new();
    for rename in scope.review.renamed_between(since, scope.version) {
        lines.push_str(&format!("- {} is now {}\n", rename.from, rename.to));
    }
    if lines.is_empty() {
        return String::new();
    }

    format!(
        "\n## Renamed files\n\nThese files moved since you last read them. The review tracks each \
         under its new path. Changes and comments below use the new paths, and your tool calls \
         should too.\n\n{lines}"
    )
}

/// `text`, each line after its number: ` 9 | line`.
///
/// Every line opens with its number, so no line of the text can close the code
/// block holding it.
fn numbered(text: &str) -> String {
    let lines = Text::new(text).shown();
    let width = lines.len().to_string().len();

    lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let number = index + 1;
            match line.trim_end_matches(['\n', '\r']) {
                "" => format!("{number:>width$} |\n"),
                line => format!("{number:>width$} | {line}\n"),
            }
        })
        .collect()
}

/// What changed in the files from version `from` to the scope's, under
/// `heading` and `note`; nothing when nothing did.
fn changes(scope: &Scope<'_>, from: u32, heading: &str, note: &str) -> String {
    let span = [from, scope.version];
    let changes = view::changes(scope.id, scope.review, span, None, scope.texts);
    if changes.files.is_empty() {
        return String::new();
    }
    let diff = render::diff(&changes);

    format!("\n## {heading}\n\n{note}\n\n```diff\n{diff}```\n")
}

/// How far the reviewer has read each file they said so of, as the scope's
/// version holds it; nothing when they said so of none.
fn read_so_far(scope: &Scope<'_>) -> String {
    let (review, shown) = (scope.review, scope.version);
    let files: String = review
        .progress
        .read_until
        .iter()
        .filter_map(|(path, found)| {
            let line = view::read_until(review, path, found, shown, scope.texts)
                .projected?
                .range?;

            Some(format!("- {path}: through line {line}\n"))
        })
        .collect();
    if files.is_empty() {
        return String::new();
    }

    format!(
        "\n## Read so far\n\nThe reviewer has read these files this far, and no further. The \
         lines after are unread: that they carry no comment says nothing about them, and comments \
         on them may follow in a later pass.\n\n{files}"
    )
}

/// The passages the reviewer approved that stand unchanged in the scope's
/// version; nothing when there are none.
fn approved(scope: &Scope<'_>) -> String {
    let (review, shown) = (scope.review, scope.version);
    let passages: String = review
        .progress
        .approvals
        .iter()
        .filter_map(|found| {
            let view = view::approval(review, found, shown, scope.texts);
            view.anchor.projected.as_ref()?;
            let opening = render::opening(view.excerpt.as_deref().unwrap_or_default());

            Some(format!(
                "- {}, from \"{opening}\"\n",
                render::place(&view.anchor, shown)
            ))
        })
        .collect();
    if passages.is_empty() {
        return String::new();
    }

    format!(
        "\n## Approved\n\nThe reviewer read these passages and approved them as they stand. Leave \
         them as they are, unless acting on a comment needs one changed; say so in your reply \
         when it does.\n\n{passages}"
    )
}

/// One comment the pass sends: where it is, the text it is on, and what the
/// reviewer wrote in it since the assistant last did.
fn comment(prompt: &Prompt<'_>, found: &Comment) -> String {
    let shown = prompt.pass.version;
    let view = view::comment(prompt.id, prompt.review, found, shown, prompt.texts);

    let mut out = format!("\n### {}\n", heading(&view, shown, false));
    let (body, unanswered) = found.unanswered();
    if let Some(instruction) = view
        .proposal
        .as_ref()
        .and_then(referred_instruction)
        .filter(|_| body)
    {
        out.push_str(&format!("\n{instruction}\n"));
    }
    out.push_str(&render::excerpt(&view));

    if body && !view.body.is_empty() {
        out.push_str(&format!("\n{}\n", view.body));
    }
    let moved = found.moves_told_in(prompt.pass.number);
    for moved in moved.filter_map(view::move_view) {
        out.push_str(&render::moved(&moved));
    }
    // The reviewer's reply after a delegate's comment or reply is their note on
    // it.
    let mut noting = found.proposal.is_some();
    // The same replies as `view` carries them, which name a delegate's profile,
    // without a note on an answer reopening set aside.
    let since = found.replies.len().saturating_sub(unanswered.len());
    let replies = view
        .replies
        .iter()
        .enumerate()
        .skip(since)
        .filter(|(index, _)| !found.set_aside(*index))
        .map(|(_, reply)| reply);
    for reply in replies {
        let label = match &reply.proposal {
            Some(proposal) => {
                noting = true;
                format!("Reply {}", by_delegate(proposal))
            }
            None if noting && reply.role == Role::Reviewer => "The reviewer's note".to_owned(),
            None => {
                noting = false;
                "Reply".to_owned()
            }
        };
        out.push_str(&format!("\n#### {label}\n"));
        if let Some(instruction) = reply.proposal.as_ref().and_then(referred_instruction) {
            out.push_str(&format!("\n{instruction}\n"));
        }
        out.push_str(&format!("\n{}\n", reply.body));
    }

    out
}

/// Return the referral instruction for `proposal`, or `None` if it was not
/// referred.
fn referred_instruction(proposal: &ProposalView) -> Option<&'static str> {
    proposal.referred_at?;

    Some(if proposal.edit {
        REFERRED_EDIT_INSTRUCTION
    } else {
        REFERRED_INSTRUCTION
    })
}

/// Render the `## Automated review` section for a run started by an automated
/// review, or an empty string for a manual run.
///
/// Embedded directly in the prompt so models receive automated review rules
/// regardless of the workspace `review.toml` and `delegate.toml` versions.
fn automated_section(review: &Review, kind: RunKind, number: u32) -> String {
    let Some((automation, round)) = review.automations.for_run(kind, number) else {
        return String::new();
    };
    let (max, name) = (automation.max_rounds, automation.number);
    let body = match kind {
        RunKind::Pass => format!(
            "This pass is round {round} of at most {max} in automated review {name}. The reviewer \
             does not read between rounds: the comments proposed by the delegated review were \
             referred to you unread, with edits allowed.\n\n{}",
            escalation_notice(automation.escalate)
        ),
        RunKind::Delegation => format!(
            "This delegated review is round {round} of at most {max} in automated review {name}. \
             The reviewer does not read between rounds: your proposals go to the assistant \
             unread, and the assistant may edit files to address them."
        ),
    };
    let remaining = rounds_remaining_notice(max.saturating_sub(round))
        .map_or_else(String::new, |notice| format!("\n\n{notice}"));

    format!("\n## Automated review\n\n{body}{remaining}\n")
}

/// Return the escalation instructions for an automated review pass.
fn escalation_notice(allowed: bool) -> &'static str {
    if allowed {
        "You may reply `escalate` to a comment that is too significant to settle without the \
         reviewer. Do not edit files for an escalated comment: the automated review ends when this \
         pass finishes, and the comment waits for the reviewer. Answer all other comments as usual."
    } else {
        "The verdict `escalate` is not available in this automated review; reply `ask` to any \
         comment that needs the reviewer."
    }
}

/// Return a remaining-rounds notice when `left` is at most
/// [`MAX_COUNTDOWN_ROUNDS`].
fn rounds_remaining_notice(left: u32) -> Option<&'static str> {
    match left {
        0 => Some("This is the last round."),
        1 => Some("One round remains after this one."),
        2 => Some("Two rounds remain after this one."),
        MAX_COUNTDOWN_ROUNDS => Some("Three rounds remain after this one."),
        _ => None,
    }
}

/// What a delegated review's message is made of.
pub(crate) struct DelegationPrompt<'a> {
    pub id: ReviewId,
    pub review: &'a Review,
    pub delegation: &'a Delegation,

    /// The latest earlier run in the same conversation, which a later run's
    /// message reports on; `None` for the conversation's first run.
    pub previous: Option<&'a Delegation>,

    /// Every blob [`delegation_blobs`] names.
    pub texts: &'a Texts,
}

impl DelegationPrompt<'_> {
    fn scope(&self) -> Scope<'_> {
        Scope {
            id: self.id,
            review: self.review,
            version: self.delegation.version,
            texts: self.texts,
        }
    }
}

/// The blobs [`delegation_message`] reads for `delegation` of `review`,
/// reporting on `previous`.
pub(crate) fn delegation_blobs<'a>(
    review: &'a Review,
    delegation: &Delegation,
    previous: Option<&Delegation>,
) -> BTreeSet<&'a str> {
    let shown = delegation.version;
    let files = match previous {
        None => file_blobs(review, shown),
        Some(previous) => view::change_blobs(review, [previous.version, shown]),
    };
    let comments = review
        .comments
        .iter()
        .flat_map(|comment| view::blobs_of(review, comment, shown));

    files
        .into_iter()
        .chain(comments)
        .chain(view::progress_blobs(review, shown))
        .collect()
}

/// The message `prompt` describes.
pub(crate) fn delegation_message(prompt: &DelegationPrompt<'_>) -> String {
    let scope = prompt.scope();
    let delegation = prompt.delegation;
    let mut out = format!(
        "# Review {}, delegated review {} ({})\n",
        prompt.id, delegation.number, delegation.profile
    );
    if let Some(message) = &delegation.message {
        out.push_str(&format!("\n{message}\n"));
    }
    out.push_str(&automated_section(
        prompt.review,
        RunKind::Delegation,
        delegation.number,
    ));

    match prompt.previous {
        None => out.push_str(&files(&scope)),
        Some(previous) => {
            out.push_str(&renamed(&scope, previous.version));
            out.push_str(&changes(
                &scope,
                previous.version,
                &format!("Changes since delegated review {}", previous.number),
                "The reviewer or the assistant changed the files since you last read them.",
            ));
            out.push_str(&fates(prompt));
        }
    }
    out.push_str(&read_so_far(&scope));
    out.push_str(&approved(&scope));
    out.push_str(&threads(prompt));

    out
}

/// What became of the proposals of the earlier runs in the delegate's
/// conversation: waiting, endorsed, referred, dismissed (shared or not), sent,
/// or resolved, and the replies sent into a thread; the reviewer's notes are in
/// the threads after.
fn fates(prompt: &DelegationPrompt<'_>) -> String {
    let review = prompt.review;
    let conversation = prompt.delegation.conversation.as_deref();
    let mut lines = String::new();
    for earlier in review
        .delegations
        .list
        .iter()
        .filter(|found| found.number < prompt.delegation.number)
        .filter(|found| found.conversation.as_deref() == conversation)
    {
        for comment in &review.comments {
            let Some(proposal) = &comment.proposal else {
                continue;
            };
            if proposal.delegation != earlier.number {
                continue;
            }
            lines.push_str(&format!(
                "- {}#{}: {}\n",
                prompt.id,
                comment.number,
                proposal_status(comment, proposal)
            ));
        }
        for comment in &review.comments {
            for proposed in comment
                .replies
                .iter()
                .filter_map(|reply| reply.proposed.as_ref())
                .filter(|proposed| proposed.proposal.delegation == earlier.number)
            {
                lines.push_str(&format!(
                    "- {id}#{}: sent to the assistant as a reply in {id}#{}\n",
                    proposed.number,
                    comment.number,
                    id = prompt.id
                ));
            }
        }
    }
    if lines.is_empty() {
        return String::new();
    }

    format!(
        "\n## Your earlier proposals\n\nThe reviewer answered your earlier proposals; their notes \
         are in the threads below. Don't re-propose a dismissed finding unless the text changed \
         in a way that makes it valid.\n\n{lines}"
    )
}

/// Describe the reviewer's answer and pass delivery status for a delegated
/// proposal.
fn proposal_status(comment: &Comment, proposal: &Proposal) -> String {
    let dismissed = proposal.dismissed_at.is_some();
    let referred = proposal.referred_at.is_some();
    // Who referred it, and what the assistant was sent it for.
    let (referrer, sent_to) = match (proposal.automation, proposal.edit) {
        (Some(number), _) => (format!("automated review {number}"), "act on"),
        (None, true) => ("the reviewer".to_owned(), "act on"),
        (None, false) => ("the reviewer".to_owned(), "evaluate"),
    };

    match comment.status() {
        Status::Proposed => "still waiting for the reviewer".to_owned(),
        Status::Dismissed => "dismissed by the reviewer".to_owned(),
        Status::Draft if dismissed => {
            "dismissed by the reviewer, who asks the assistant's view on it".to_owned()
        }
        Status::Draft if referred => {
            format!("referred by {referrer} to the assistant, for the next pass")
        }
        Status::Draft => "endorsed by the reviewer, for the next pass".to_owned(),
        Status::Open if dismissed => {
            "dismissed by the reviewer, and sent to the assistant for its view".to_owned()
        }
        Status::Open if referred => {
            format!("referred by {referrer}, and sent to the assistant to {sent_to}")
        }
        Status::Open => "endorsed by the reviewer, and sent to the assistant".to_owned(),
        Status::Resolved => "sent to the assistant, and resolved".to_owned(),
    }
}

/// Every comment the review holds and its whole thread, as they read now in the
/// delegated review's version: the delegate's own earlier proposals too, with
/// the reviewer's edits and the assistant's replies to them.
///
/// Sent whole on every run, while the files are sent as what changed: a thread
/// changes in place, as an edit to a draft or a reply does, which a list of
/// what is new since the last run would miss.
fn threads(prompt: &DelegationPrompt<'_>) -> String {
    let out: String = prompt
        .review
        .comments
        .iter()
        .map(|comment| thread(prompt, comment))
        .collect();
    if out.is_empty() {
        return String::new();
    }

    format!(
        "\n## Comments\n\nExisting comments in the review, including your earlier proposals. \
         Don't duplicate an existing comment.\n{out}"
    )
}

/// One comment and its whole thread, as the delegated review's version holds
/// it.
fn thread(prompt: &DelegationPrompt<'_>, comment: &Comment) -> String {
    let shown = prompt.delegation.version;
    let view = view::comment(prompt.id, prompt.review, comment, shown, prompt.texts);

    let mut out = format!("\n### {}\n", heading(&view, shown, true));
    out.push_str(&render::excerpt(&view));
    if !view.body.is_empty() {
        out.push_str(&format!("\n{}\n", view.body));
    }
    for reply in view.replies.iter().chain(&view.draft_reply) {
        let verdict = reply
            .verdict
            .map_or_else(String::new, |verdict| format!(", {verdict}"));
        let from = match (&reply.proposal, reply.role) {
            (Some(proposal), _) => by_delegate(proposal),
            (None, Role::Reviewer) => "from the reviewer".to_owned(),
            (None, Role::Assistant) => "from the assistant".to_owned(),
        };
        out.push_str(&format!("\n#### Reply {from}{verdict}\n\n{}\n", reply.body));
    }

    out
}

/// Format a comment heading such as `R-1h4k2m9#2 at docs/a.md:60-64,
/// suggestion`, including the status when `status` is true (for example,
/// `R-1h4k2m9#2 at docs/a.md:60-64, draft, suggestion`) and `, question` for
/// question comments.
fn heading(view: &CommentView, shown: u32, status: bool) -> String {
    let on = if view.anchor.range.is_some() {
        "at"
    } else {
        "on"
    };
    let mut heading = format!("{} {on} {}", view.id, render::place(&view.anchor, shown));
    if status {
        heading.push_str(&format!(", {}", view.status));
    }
    if view.suggestion.is_some() {
        heading.push_str(", suggestion");
    }
    if view.question {
        heading.push_str(", question");
    }
    if view.role == Role::Assistant {
        heading.push_str(", opened by the assistant");
    }
    if let Some(proposal) = &view.proposal {
        heading.push_str(&format!(", {}", by_delegate(proposal)));
    }
    if let Some(thread) = view.reply_to {
        // `view.id` is `R-1h4k2m9#9`, and the thread is in the same review.
        let review = view
            .id
            .rsplit_once('#')
            .map_or(view.id.as_str(), |(review, _)| review);
        heading.push_str(&format!(", a reply in {review}#{thread}"));
    }

    heading
}

/// Who wrote a delegate's comment or reply, and how the reviewer answered it:
/// `by rfd's delegated review, endorsed by the reviewer`.
///
/// A referred one says who referred it: the reviewer, or `automated review 1,
/// unanswered by the reviewer`.
fn by_delegate(proposal: &ProposalView) -> String {
    let answer = match (
        proposal.endorsed_at,
        proposal.referred_at,
        proposal.dismissed_at,
        proposal.shared,
    ) {
        (Some(_), ..) => "endorsed by the reviewer".to_owned(),
        (None, Some(_), ..) => referred_by(proposal),
        (None, None, Some(_), true) => {
            "dismissed by the reviewer, who asks for your view on the dismissal".to_owned()
        }
        (None, None, Some(_), false) => "dismissed by the reviewer".to_owned(),
        (None, None, None, _) => "waiting for the reviewer".to_owned(),
    };

    format!("by {}'s delegated review, {answer}", proposal.profile)
}

/// Format the referrer and edit permission for a referred proposal.
fn referred_by(proposal: &ProposalView) -> String {
    match (proposal.automation, proposal.edit) {
        (Some(number), _) => {
            format!("referred by automated review {number}, unanswered by the reviewer")
        }
        (None, true) => "referred by the reviewer, with edits allowed".to_owned(),
        (None, false) => "referred by the reviewer for evaluation".to_owned(),
    }
}

#[cfg(test)]
#[path = "prompt_tests.rs"]
mod tests;
