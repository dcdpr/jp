//! Validation and rendering of interactive rebase `todo` lists.

use std::collections::HashSet;

use serde::Deserialize;

/// Single entry in a `git_rebase` `todo` list.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TodoEntry {
    /// Commit SHA or git revision.
    pub commit: String,

    pub action: TodoAction,

    /// Replacement commit message, used by `reword` and `squash`.
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TodoAction {
    /// Replay the commit unchanged.
    Pick,

    /// Replay the commit with a new message.
    Reword,

    /// Combine into the previous commit, using `message` if given or joining
    /// both messages.
    Squash,

    /// Combine into the previous commit, keeping the previous commit's message.
    Fixup,

    /// Drop the commit.
    Drop,
}

impl TodoAction {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Pick => "pick",
            Self::Reword => "reword",
            Self::Squash => "squash",
            Self::Fixup => "fixup",
            Self::Drop => "drop",
        }
    }
}

/// A commit on the branch being rebased.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BranchCommit {
    pub sha: String,
    pub subject: String,
}

impl BranchCommit {
    pub fn describe(&self) -> String {
        let short = self.sha.get(..7).unwrap_or(&self.sha);
        format!("{short} ({})", self.subject)
    }
}

/// Validated entry ready to render as a git rebase todo line.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct TodoLine {
    pub action: TodoAction,

    /// Full SHA of the commit named by the entry.
    pub commit: String,

    /// Replacement message; when set, the rendered line references a
    /// `commit-tree` copy.
    pub message: Option<String>,
}

impl TodoLine {
    /// Render this line for git's rebase todo file using `commit` (either the
    /// original commit SHA or a `commit-tree` copy carrying [`Self::message`]).
    ///
    /// `reword` renders as `pick <copy>`.
    /// `squash` with a message renders as `fixup -C <copy>`, which takes the
    /// copy's message.
    pub fn render(&self, commit: &str) -> String {
        match (self.action, self.message.is_some()) {
            (TodoAction::Reword, _) => format!("pick {commit}"),
            (TodoAction::Squash, true) => format!("fixup -C {commit}"),
            (action, _) => format!("{} {commit}", action.as_str()),
        }
    }
}

/// Validated todo plan ready to render.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Todo {
    pub lines: Vec<TodoLine>,

    /// Commits skipped because the upstream already contains their changes,
    /// formatted as `<short sha> (<subject>)`.
    pub already_upstream: Vec<String>,
}

/// Validate `entries` against the branch commits and build a [`Todo`] plan.
///
/// `replayed` contains the commits git will replay (oldest first).
/// `already_upstream` contains branch commits whose changes are already in the
/// upstream and will be skipped.
/// Each element of `entries` pairs a resolved full SHA with its [`TodoEntry`].
///
/// # Errors
///
/// Returns a user-facing error message if an entry names a commit outside the
/// branch or duplicates a commit, if any replayed commit is omitted, if
/// `message` is invalid for the action, or if the first kept commit uses
/// `squash` or `fixup`.
pub(super) fn plan_todo(
    replayed: &[BranchCommit],
    already_upstream: &[BranchCommit],
    entries: &[(String, &TodoEntry)],
) -> Result<Todo, String> {
    let mut seen = HashSet::new();
    let mut todo = Todo {
        lines: vec![],
        already_upstream: vec![],
    };
    let mut kept_any = false;

    for (sha, entry) in entries {
        if !seen.insert(sha.as_str()) {
            return Err(format!("`{}` is listed twice.", entry.commit));
        }
        let message = validate_message(entry)?;

        if let Some(commit) = already_upstream.iter().find(|c| &c.sha == sha) {
            todo.already_upstream.push(commit.describe());
            continue;
        }
        if !replayed.iter().any(|c| &c.sha == sha) {
            return Err(format!(
                "`{}` is not one of the commits being replayed. Commits being replayed (oldest \
                 first): {}.",
                entry.commit,
                describe_all(replayed.iter())
            ));
        }

        let action = entry.action;
        if matches!(action, TodoAction::Squash | TodoAction::Fixup) && !kept_any {
            return Err(format!(
                "`{}` of `{}` has no earlier commit to fold into.",
                action.as_str(),
                entry.commit
            ));
        }
        kept_any |= action != TodoAction::Drop;

        todo.lines.push(TodoLine {
            action,
            commit: sha.clone(),
            message: message.map(str::to_owned),
        });
    }

    let missing: Vec<&BranchCommit> = replayed
        .iter()
        .filter(|c| !seen.contains(c.sha.as_str()))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "The todo omits {}. List every commit being replayed, using `drop` for commits to \
             remove.",
            describe_all(missing.into_iter())
        ));
    }

    Ok(todo)
}

/// Validate that `entry.message` matches `entry.action`, returning the
/// non-blank message if present.
fn validate_message(entry: &TodoEntry) -> Result<Option<&str>, String> {
    let message = entry
        .message
        .as_deref()
        .filter(|message| !message.trim().is_empty());

    match (entry.action, message) {
        (TodoAction::Reword, None) => Err(format!(
            "`reword` on `{}` requires a `message`.",
            entry.commit
        )),
        (TodoAction::Pick | TodoAction::Fixup | TodoAction::Drop, Some(_)) => Err(format!(
            "`{}` on `{}` does not accept a `message`.",
            entry.action.as_str(),
            entry.commit
        )),
        _ => Ok(message),
    }
}

fn describe_all<'a>(commits: impl Iterator<Item = &'a BranchCommit>) -> String {
    commits
        .map(BranchCommit::describe)
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
#[path = "todo_tests.rs"]
mod tests;
