//! The commit list of a `git_rebase` with a `todo`, checked against the branch
//! and turned into the lines of the todo script `git rebase --interactive`
//! replays.

use std::collections::HashSet;

use serde::Deserialize;

/// What to do with one commit being replayed.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TodoEntry {
    /// The commit, as any revision that names it.
    pub commit: String,

    pub action: TodoAction,

    /// The new commit message, for `reword` and `squash`.
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TodoAction {
    /// Replay the commit as it is.
    Pick,

    /// Replay the commit with a new message.
    Reword,

    /// Fold the commit into the one before it, combining their messages unless
    /// a message is given.
    Squash,

    /// Fold the commit into the one before it, keeping that commit's message.
    Fixup,

    /// Leave the commit out.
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
    fn describe(&self) -> String {
        let short = self.sha.get(..7).unwrap_or(&self.sha);
        format!("{short} ({})", self.subject)
    }
}

/// One line of a todo script.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct TodoLine {
    pub action: TodoAction,

    /// The full SHA of the commit the entry named.
    pub commit: String,

    /// The commit's new message.
    ///
    /// The line then names a copy of the commit carrying the message, rather
    /// than the commit itself.
    pub message: Option<String>,
}

impl TodoLine {
    /// The line as git reads it, naming `commit`: this line's commit, or the
    /// copy of it carrying [`message`].
    ///
    /// Reword picks the copy.
    /// Squash with a message folds the copy in with `fixup -C`, which takes the
    /// copy's message.
    ///
    /// [`message`]: Self::message
    pub fn render(&self, commit: &str) -> String {
        match (self.action, self.message.is_some()) {
            (TodoAction::Reword, _) => format!("pick {commit}"),
            (TodoAction::Squash, true) => format!("fixup -C {commit}"),
            (action, _) => format!("{} {commit}", action.as_str()),
        }
    }
}

/// The checked todo, ready to render.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Todo {
    pub lines: Vec<TodoLine>,

    /// Entries left out because the upstream already has their changes,
    /// described as `<short sha> (<subject>)`.
    pub already_upstream: Vec<String>,
}

/// Check `entries` against the branch and turn them into todo lines.
///
/// `replayed` lists the commits git would replay, oldest first, and
/// `already_upstream` the commits on the branch whose changes the upstream
/// already has, which git leaves out.
/// Each entry comes with the full SHA its `commit` resolved to.
///
/// # Errors
///
/// Returns a message for the assistant when an entry names a commit that is not
/// on the branch or names one twice, when a commit being replayed has no entry,
/// when an entry's `message` does not fit its action, or when the first commit
/// kept is folded into a commit that does not exist.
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
        let message = checked_message(entry)?;

        if let Some(commit) = already_upstream.iter().find(|c| &c.sha == sha) {
            todo.already_upstream.push(commit.describe());
            continue;
        }
        if !replayed.iter().any(|c| &c.sha == sha) {
            return Err(format!(
                "`{}` is not one of the commits being replayed. They are, oldest first: {}.",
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
            "The todo leaves out {}. List every commit being replayed, with `drop` for the ones \
             to remove.",
            describe_all(missing.into_iter())
        ));
    }

    Ok(todo)
}

/// The entry's message, if it has one that is not blank, once it fits the
/// action.
fn checked_message(entry: &TodoEntry) -> Result<Option<&str>, String> {
    let message = entry
        .message
        .as_deref()
        .filter(|message| !message.trim().is_empty());

    match (entry.action, message) {
        (TodoAction::Reword, None) => {
            Err(format!("`reword` of `{}` needs a `message`.", entry.commit))
        }
        (TodoAction::Pick | TodoAction::Fixup | TodoAction::Drop, Some(_)) => Err(format!(
            "`{}` of `{}` takes no `message`.",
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
