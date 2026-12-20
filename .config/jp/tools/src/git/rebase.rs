//! `git_rebase`: replay the current branch onto an upstream, carrying
//! uncommitted changes across it.
//!
//! Uncommitted changes are committed before the rebase as a WIP commit, marked
//! with [`WIP_TRAILER`], which the rebase replays last like any other commit.
//! Once the rebase finishes or is aborted, the WIP commit is undone, leaving
//! the changes unstaged.
//!
//! Everything kept between calls is git's own: the rebase state in the git
//! directory, and the WIP commit on the branch.
//! Putting the changes back is replaying the WIP commit, so a conflict there is
//! resolved like any other, and `git rebase --continue` or `--abort` run by
//! hand leave the repository in a state the next call understands.

mod todo;

use std::{fs, io};

use camino::{Utf8Path, Utf8PathBuf};
use jp_process::{ProcessOutput, ProcessRunner, RunnerOpts, SystemProcessRunner};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
pub(crate) use todo::TodoEntry;
use todo::{BranchCommit, plan_todo};

use super::{Streams, env_from_options, unmerged_paths};
use crate::{
    to_simple_xml_with_root,
    util::{ToolResult, error},
};

/// The trailer marking the WIP commit that carries uncommitted changes across a
/// rebase.
const WIP_TRAILER: &str = "Jp-Rebase-Wip: true";

const WIP_SUBJECT: &str = "WIP: uncommitted changes set aside by git_rebase";

/// `diff3` adds the common ancestor to each conflict, which shows what each
/// side changed rather than only where they ended up.
const CONFLICT_STYLE: [&str; 2] = ["-c", "merge.conflictStyle=diff3"];

/// The sequence editor for a rebase with a `todo`.
///
/// Git runs it through `sh` with the path of its own todo appended, which this
/// overwrites with the script passed in [`TODO_VARIABLE`].
const SEQUENCE_EDITOR: &str = "printf '%s' \"$JP_REBASE_TODO\" >";

const TODO_VARIABLE: &str = "JP_REBASE_TODO";

/// What a `git_rebase` call does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RebaseAction {
    /// Replay the current branch's commits onto an upstream.
    #[default]
    Start,

    /// Commit the resolved conflicts and carry on.
    Continue,

    /// Drop the stopped commit and replay the rest.
    Skip,

    /// Put the branch and the uncommitted changes back as they were before the
    /// rebase started.
    Abort,
}

/// The arguments of a `git_rebase` call that only apply when starting one.
#[derive(Debug, Default)]
pub(crate) struct RebaseRequest {
    /// The commits after this revision are replayed.
    pub upstream: Option<String>,

    /// The revision the commits are replayed onto, if not `upstream`.
    pub onto: Option<String>,

    /// What to do with each commit, if not to replay them all as they are.
    pub todo: Option<Vec<TodoEntry>>,
}

impl RebaseRequest {
    fn check(&self, action: RebaseAction) -> Result<(), String> {
        let starting = action == RebaseAction::Start;
        if !starting && (self.upstream.is_some() || self.onto.is_some() || self.todo.is_some()) {
            return Err("`upstream`, `onto`, and `todo` only apply when starting a rebase.".into());
        }
        if starting && self.upstream.is_none() {
            return Err("Starting a rebase needs the `upstream` to replay the branch onto.".into());
        }

        let commits = self
            .todo
            .iter()
            .flatten()
            .map(|entry| entry.commit.as_str());
        let option = [self.upstream.as_deref(), self.onto.as_deref()]
            .into_iter()
            .flatten()
            .chain(commits)
            .find(|revision| revision.starts_with('-'));
        if let Some(option) = option {
            return Err(format!("`{option}` is not a revision."));
        }

        Ok(())
    }
}

/// What a `git_rebase` call did, and what state it left the repository in.
#[derive(Debug, Default, Serialize)]
struct Report {
    #[serde(rename = "fetch", skip_serializing_if = "Vec::is_empty")]
    fetches: Vec<Fetched>,

    #[serde(skip_serializing_if = "Option::is_none")]
    rebase: Option<Streams>,

    #[serde(skip_serializing_if = "Vec::is_empty")]
    already_upstream: Vec<String>,

    #[serde(rename = "conflict", skip_serializing_if = "Vec::is_empty")]
    conflicts: Vec<String>,

    outcome: String,
}

impl Report {
    fn render(mut self, outcome: impl Into<String>) -> ToolResult {
        self.outcome = outcome.into();
        to_simple_xml_with_root(&self, "git_rebase").map(Into::into)
    }
}

#[derive(Debug, Serialize)]
struct Fetched {
    remote: String,

    #[serde(flatten)]
    streams: Streams,
}

/// A command's output for a report, or nothing for a success that printed
/// nothing.
fn reported(output: &ProcessOutput) -> Option<Streams> {
    let silent = output.stdout.trim().is_empty() && output.stderr.trim().is_empty();
    (!silent || !output.success()).then(|| Streams::from(output))
}

pub(crate) async fn git_rebase(
    root: &Utf8Path,
    action: RebaseAction,
    request: RebaseRequest,
    fetch: bool,
    options: &Map<String, Value>,
) -> ToolResult {
    let mut env = vec![
        // `--continue` commits the resolved commit, and opens an editor on its
        // message that nobody is watching. `true` keeps the message as it was.
        ("GIT_EDITOR", "true"),
        // The terminal belongs to JP while a tool runs, so git must not ask for
        // a password on it. Credential helpers and SSH agents still answer.
        ("GIT_TERMINAL_PROMPT", "0"),
    ];
    env.extend(env_from_options(options));

    let repo = Repo {
        root,
        runner: &SystemProcessRunner,
        env: &env,
    };
    git_rebase_impl(&repo, action, &request, fetch)
}

fn git_rebase_impl<R: ProcessRunner>(
    repo: &Repo<'_, R>,
    action: RebaseAction,
    request: &RebaseRequest,
    fetch: bool,
) -> ToolResult {
    if let Err(message) = request.check(action) {
        return error(message);
    }

    let paths = repo.paths()?;
    match action {
        RebaseAction::Start => start(repo, &paths, request, fetch),
        RebaseAction::Continue | RebaseAction::Skip => resume(repo, &paths, action),
        RebaseAction::Abort => abort(repo, &paths),
    }
}

fn start<R: ProcessRunner>(
    repo: &Repo<'_, R>,
    paths: &GitPaths,
    request: &RebaseRequest,
    fetch: bool,
) -> ToolResult {
    if paths.in_progress() {
        return error("A rebase is already in progress. Continue, skip, or abort it first.");
    }

    let upstream = request.upstream.as_deref().unwrap_or_default();
    let onto = request.onto.as_deref();
    let mut report = Report::default();

    if fetch {
        report.fetches = match fetch_remotes(repo, &[Some(upstream), onto])? {
            Ok(fetches) => fetches,
            Err(message) => return error(message),
        };
    }
    for revision in [Some(upstream), onto].into_iter().flatten() {
        if repo.commit_of(revision)?.is_none() {
            return error(format!("`{revision}` is not a commit."));
        }
    }

    // Planned before the WIP commit exists, so it is not one of the commits
    // the todo must list.
    let script = match &request.todo {
        Some(entries) => match todo_script(repo, upstream, entries)? {
            Ok((script, already_upstream)) => {
                report.already_upstream = already_upstream;
                Some(script)
            }
            Err(message) => return error(message),
        },
        None => None,
    };

    let wip = set_aside(repo, onto.unwrap_or(upstream))?;

    let mut args = CONFLICT_STYLE.to_vec();
    // The todo names copies of reworded commits in place of the originals.
    args.extend(["-c", "rebase.missingCommitsCheck=ignore"]);
    // A commit that becomes empty is dropped, including the WIP commit when the
    // upstream already has the same changes.
    args.extend(["rebase", "--no-autostash", "--empty=drop"]);
    let script = script.map(|mut script| {
        if let Some(wip) = &wip {
            script.push_str(&format!("pick {wip}\n"));
        }
        args.push("--interactive");
        script
    });
    if let Some(onto) = onto {
        args.extend(["--onto", onto]);
    }
    args.push(upstream);

    let output = match &script {
        Some(script) => repo.run_with(&args, &[
            ("GIT_SEQUENCE_EDITOR", SEQUENCE_EDITOR),
            (TODO_VARIABLE, script),
        ])?,
        None => repo.run(&args)?,
    };
    report.rebase = reported(&output);

    if output.success() || paths.in_progress() {
        return settle(repo, paths, report);
    }

    // Git refused before replaying anything, such as when a `pre-rebase` hook
    // rejects it, so the branch has not moved.
    take_back(repo)?;
    report.render("The rebase did not start; see git's output.")
}

/// Continue or skip a stopped rebase, or finish one that was continued outside
/// this tool.
fn resume<R: ProcessRunner>(
    repo: &Repo<'_, R>,
    paths: &GitPaths,
    action: RebaseAction,
) -> ToolResult {
    if !paths.in_progress() {
        // Finished by hand, leaving the WIP commit for this call to undo.
        if repo.is_wip("HEAD")? {
            return settle(repo, paths, Report::default());
        }
        return error("No rebase in progress.");
    }

    let flag = if action == RebaseAction::Skip {
        if repo.stopped_on_wip()? {
            return error(
                "The rebase stopped putting the uncommitted changes back, and skipping would \
                 discard them. Resolve the conflicts and continue, or abort.",
            );
        }
        "--skip"
    } else {
        "--continue"
    };
    let mut args = CONFLICT_STYLE.to_vec();
    args.extend(["rebase", flag]);

    let output = repo.run(&args)?;
    let report = Report {
        rebase: reported(&output),
        ..Report::default()
    };
    settle(repo, paths, report)
}

fn abort<R: ProcessRunner>(repo: &Repo<'_, R>, paths: &GitPaths) -> ToolResult {
    let mut report = Report::default();
    if paths.in_progress() {
        let output = repo.run(&["rebase", "--abort"])?;
        report.rebase = reported(&output);
        if !output.success() {
            return report.render("Aborting the rebase failed; see git's output.");
        }
    } else if !repo.is_wip("HEAD")? {
        return error("No rebase in progress.");
    }

    take_back(repo)?;
    report.render(
        "The rebase was aborted. The branch is back where it was before the rebase started, and \
         any uncommitted changes are back in the working tree, unstaged.",
    )
}

/// Report on the repository after a rebase command: stopped, or finished with
/// the uncommitted changes taken back out of their WIP commit.
fn settle<R: ProcessRunner>(
    repo: &Repo<'_, R>,
    paths: &GitPaths,
    mut report: Report,
) -> ToolResult {
    if !paths.in_progress() {
        if take_back(repo)? {
            return report.render(
                "The rebase is complete, and the uncommitted changes are back in the working \
                 tree, unstaged.",
            );
        }
        return report.render("The rebase is complete.");
    }

    // The conflict list is a convenience on top of git's own report, which
    // names the conflicting files too, so failing to read it is not worth
    // hiding that report behind an error.
    report.conflicts = repo.unmerged().unwrap_or_default();

    if repo.stopped_on_wip()? {
        return report.render(
            "Every commit is replayed, but putting the uncommitted changes back conflicted. \
             Resolve each path with `git_resolve`, where `ours` is the rebased branch and \
             `theirs` the uncommitted changes, then continue.",
        );
    }

    let mut outcome = if report.conflicts.is_empty() {
        "The rebase stopped without conflicts; see git's output. Fix the cause and continue, skip \
         the commit, or abort."
            .to_owned()
    } else {
        "The rebase stopped on conflicts. Resolve each path with `git_resolve`, then continue."
            .to_owned()
    };
    if paths.carrying_wip(repo)? {
        outcome.push_str(
            " The uncommitted changes are set aside as the last commit being replayed, and come \
             back when the rebase finishes.",
        );
    }

    report.render(outcome)
}

/// Commit the uncommitted changes as a WIP commit on top of `HEAD`.
///
/// Returns the WIP commit, or `None` when there were no changes.
/// Untracked files stay out of it, except those `base`, the commit the branch
/// is replayed onto, adds: checking it out would refuse to overwrite them.
/// The commit is written without running hooks or signing it.
fn set_aside<R: ProcessRunner>(repo: &Repo<'_, R>, base: &str) -> crate::Result<Option<String>> {
    // Against the index, an intent-to-add file is all added lines.
    let intent_to_add =
        nul_list(&repo.output(&["diff", "--name-only", "--diff-filter=A", "-z"])?);
    let untracked =
        nul_list(&repo.output(&["ls-files", "--others", "--exclude-standard", "-z"])?);
    let added = nul_list(&repo.output(&[
        "diff",
        "--name-only",
        "--diff-filter=A",
        "-z",
        "HEAD",
        base,
        "--",
    ])?);

    repo.output(&["add", "--update"])?;
    let new: Vec<&str> = intent_to_add
        .iter()
        .chain(untracked.iter().filter(|path| added.contains(path)))
        .map(String::as_str)
        .collect();
    if !new.is_empty() {
        repo.output(&with_paths(&["add"], &new))?;
    }

    let tree = repo.output(&["write-tree"])?;
    let head = repo.output(&["rev-parse", "HEAD", "HEAD^{tree}"])?;
    let (Some(head), Some(head_tree)) = (head.lines().next(), head.lines().nth(1)) else {
        return Err("git rev-parse printed fewer revisions than asked for".into());
    };
    if tree.trim() == head_tree {
        return Ok(None);
    }

    let message = format!("{WIP_SUBJECT}\n\n{WIP_TRAILER}\n");
    let wip = repo.commit_tree(tree.trim(), &[head], &message, &[])?;
    repo.output(&[
        "update-ref",
        "-m",
        "git_rebase: set aside uncommitted changes",
        "HEAD",
        &wip,
        head,
    ])?;

    Ok(Some(wip))
}

/// Undo the WIP commits at `HEAD`, leaving their changes in the working tree,
/// unstaged, and the files they add intent-to-add.
///
/// Returns whether there were any.
fn take_back<R: ProcessRunner>(repo: &Repo<'_, R>) -> crate::Result<bool> {
    let mut count = 0;
    while repo.is_wip(&format!("HEAD~{count}"))? {
        count += 1;
    }
    if count == 0 {
        return Ok(false);
    }

    repo.output(&[
        "reset",
        "--quiet",
        "--mixed",
        "-N",
        &format!("HEAD~{count}"),
    ])?;
    Ok(true)
}

/// Check `entries` against the branch, and render them as a todo script.
///
/// Returns the script and the commits left out because the upstream already has
/// them, or a message for the assistant.
fn todo_script<R: ProcessRunner>(
    repo: &Repo<'_, R>,
    upstream: &str,
    entries: &[TodoEntry],
) -> crate::Result<Result<(String, Vec<String>), String>> {
    let branch = repo.branch_commits(&[&format!("{upstream}..HEAD")])?;
    // What git itself replays: commits whose changes the upstream already has
    // are left out.
    let replayed = repo.branch_commits(&[
        "--cherry-pick",
        "--right-only",
        &format!("{upstream}...HEAD"),
    ])?;
    let already_upstream: Vec<BranchCommit> = branch
        .into_iter()
        .filter(|commit| !replayed.contains(commit))
        .collect();

    let mut resolved = vec![];
    for entry in entries {
        let Some(sha) = repo.commit_of(&entry.commit)? else {
            return Ok(Err(format!("`{}` is not a commit.", entry.commit)));
        };
        resolved.push((sha, entry));
    }

    let todo = match plan_todo(&replayed, &already_upstream, &resolved) {
        Ok(todo) => todo,
        Err(message) => return Ok(Err(message)),
    };

    let mut script = String::new();
    for line in &todo.lines {
        let commit = match &line.message {
            Some(message) => repo.with_message(&line.commit, message)?,
            None => line.commit.clone(),
        };
        script.push_str(&line.render(&commit));
        script.push('\n');
    }

    Ok(Ok((script, todo.already_upstream)))
}

/// `git --literal-pathspecs <command> -- <paths>`, so a path is never read as a
/// pattern.
fn with_paths<'a>(command: &[&'a str], paths: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["--literal-pathspecs"];
    args.extend(command);
    args.push("--");
    args.extend(paths);
    args
}

fn nul_list(output: &str) -> Vec<String> {
    output
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Fetch the remotes that `revisions` are remote-tracking branches of.
///
/// Returns each remote with its fetch output, or the message for the first
/// fetch that failed.
fn fetch_remotes<R: ProcessRunner>(
    repo: &Repo<'_, R>,
    revisions: &[Option<&str>],
) -> crate::Result<Result<Vec<Fetched>, String>> {
    let remotes = repo.output(&["remote"])?;
    let remotes: Vec<String> = remotes.lines().map(str::to_owned).collect();

    let mut fetches = vec![];
    for remote in remotes_of(revisions, &remotes) {
        let output = repo.run(&["fetch", remote])?;
        if !output.success() {
            return Ok(Err(format!(
                "Fetching `{remote}` failed, so the rebase did not start: {}",
                output.stderr.trim()
            )));
        }
        fetches.push(Fetched {
            remote: remote.to_owned(),
            streams: Streams::from(&output),
        });
    }

    Ok(Ok(fetches))
}

/// The configured remotes that `revisions` are remote-tracking branches of,
/// each once, in the order the revisions name them.
///
/// A revision belongs to the remote whose name, followed by `/`, is its longest
/// prefix, so `origin/main~2` belongs to `origin`.
/// A revision matching no remote, such as a local branch or a commit hash,
/// belongs to none.
fn remotes_of<'a>(revisions: &[Option<&str>], remotes: &'a [String]) -> Vec<&'a str> {
    let mut matched = vec![];
    for revision in revisions.iter().flatten() {
        let remote = remotes
            .iter()
            .filter(|remote| {
                revision
                    .strip_prefix(remote.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
            })
            .max_by_key(|remote| remote.len());

        if let Some(remote) = remote
            && !matched.contains(&remote.as_str())
        {
            matched.push(remote.as_str());
        }
    }

    matched
}

/// Where git keeps a rebase in progress in this worktree.
struct GitPaths {
    rebase_merge: Utf8PathBuf,
    rebase_apply: Utf8PathBuf,
}

impl GitPaths {
    fn in_progress(&self) -> bool {
        self.rebase_merge.exists() || self.rebase_apply.exists()
    }

    /// Whether the branch being rebased ends in a WIP commit, which is then
    /// still to be replayed or being replayed.
    fn carrying_wip<R: ProcessRunner>(&self, repo: &Repo<'_, R>) -> crate::Result<bool> {
        let orig_head = match fs::read_to_string(self.rebase_merge.join("orig-head")) {
            Ok(sha) => sha,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };

        repo.is_wip(orig_head.trim())
    }
}

/// The repository a rebase runs in, and how to run git there.
struct Repo<'a, R> {
    root: &'a Utf8Path,
    runner: &'a R,
    env: &'a [(&'a str, &'a str)],
}

impl<R: ProcessRunner> Repo<'_, R> {
    fn run(&self, args: &[&str]) -> io::Result<ProcessOutput> {
        self.runner.run_with_env("git", args, self.root, self.env)
    }

    /// Run git with `extra` set on top of the usual environment.
    fn run_with(&self, args: &[&str], extra: &[(&str, &str)]) -> io::Result<ProcessOutput> {
        let env: Vec<(&str, &str)> = self.env.iter().chain(extra).copied().collect();
        self.runner.run_with_env("git", args, self.root, &env)
    }

    /// Run git and return its standard output.
    ///
    /// # Errors
    ///
    /// Returns an error when git cannot be started or exits non-zero.
    fn output(&self, args: &[&str]) -> crate::Result<String> {
        let output = self.run(args)?;
        if !output.success() {
            return Err(format!("git {} failed: {}", args.join(" "), output.stderr.trim()).into());
        }

        Ok(output.stdout)
    }

    /// The full SHA of the commit `revision` names, or `None` if it names none.
    fn commit_of(&self, revision: &str) -> crate::Result<Option<String>> {
        let revision = format!("{revision}^{{commit}}");
        let output = self.run(&["rev-parse", "--verify", "--quiet", &revision])?;
        Ok(output.success().then(|| output.stdout.trim().to_owned()))
    }

    /// Whether `revision` is a WIP commit carrying uncommitted changes.
    ///
    /// A revision that names no commit, such as `HEAD~1` of a root commit, is
    /// not.
    fn is_wip(&self, revision: &str) -> crate::Result<bool> {
        let Some(sha) = self.commit_of(revision)? else {
            return Ok(false);
        };
        let message = self.output(&["log", "-1", "--format=%B", &sha])?;
        Ok(message.lines().any(|line| line == WIP_TRAILER))
    }

    /// Whether the rebase stopped while replaying a WIP commit.
    fn stopped_on_wip(&self) -> crate::Result<bool> {
        self.is_wip("REBASE_HEAD")
    }

    /// Write a commit of `tree` on `parents`, with `message`, returning its
    /// SHA.
    ///
    /// The message goes to git on standard input, so no shell ever reads it.
    /// `extra` is set on top of the usual environment.
    fn commit_tree(
        &self,
        tree: &str,
        parents: &[&str],
        message: &str,
        extra: &[(&str, &str)],
    ) -> crate::Result<String> {
        let mut args = vec!["commit-tree", "--no-gpg-sign", tree];
        for parent in parents {
            args.extend(["-p", parent]);
        }
        args.extend(["-F", "-"]);

        let env: Vec<(&str, &str)> = self.env.iter().chain(extra).copied().collect();
        let output = self
            .runner
            .run_with_opts("git", &args, self.root, &RunnerOpts {
                env: &env,
                stdin: Some(message),
                ..RunnerOpts::default()
            })?;
        if !output.success() {
            return Err(format!("git commit-tree failed: {}", output.stderr.trim()).into());
        }

        Ok(output.stdout.trim().to_owned())
    }

    /// A copy of `commit`, with the same tree, parents, and author, carrying
    /// `message`.
    ///
    /// The copy is referenced only by the todo, so it is unreachable until the
    /// rebase replays it, and survives `git gc`'s default two-week grace for
    /// unreachable objects.
    fn with_message(&self, commit: &str, message: &str) -> crate::Result<String> {
        let fields = self.output(&[
            "log",
            "-1",
            "--date=raw",
            "--format=%T%x00%P%x00%an%x00%ae%x00%ad",
            commit,
        ])?;
        let fields: Vec<&str> = fields.trim_end_matches('\n').split('\0').collect();
        let [tree, parents, name, email, date] = fields[..] else {
            return Err(format!("git log printed unexpected fields for {commit}").into());
        };

        let parents: Vec<&str> = parents.split_whitespace().collect();
        self.commit_tree(tree, &parents, message, &[
            ("GIT_AUTHOR_NAME", name),
            ("GIT_AUTHOR_EMAIL", email),
            ("GIT_AUTHOR_DATE", date),
        ])
    }

    fn unmerged(&self) -> crate::Result<Vec<String>> {
        unmerged_paths(self.root, self.runner, self.env)
    }

    fn paths(&self) -> crate::Result<GitPaths> {
        let output = self.output(&[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "rebase-merge",
            "--git-path",
            "rebase-apply",
        ])?;
        let mut lines = output.lines().map(Utf8PathBuf::from);
        let mut next = || {
            lines
                .next()
                .ok_or("git rev-parse printed fewer paths than asked for")
        };

        Ok(GitPaths {
            rebase_merge: next()?,
            rebase_apply: next()?,
        })
    }

    /// The non-merge commits `range` selects, oldest first.
    fn branch_commits(&self, range: &[&str]) -> crate::Result<Vec<BranchCommit>> {
        let mut args = vec!["log", "--no-merges", "--reverse", "--format=%H%x09%s"];
        args.extend(range);

        Ok(self
            .output(&args)?
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(sha, subject)| BranchCommit {
                sha: sha.to_owned(),
                subject: subject.to_owned(),
            })
            .collect())
    }
}

#[cfg(test)]
#[path = "rebase_tests.rs"]
mod tests;
