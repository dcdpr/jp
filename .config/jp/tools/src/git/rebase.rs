//! `git_rebase`: replay the current branch onto an upstream, carrying
//! uncommitted changes across the rebase.
//!
//! Before starting, uncommitted changes are committed as WIP commits marked
//! with [`WIP_TRAILER`] and replayed last: one for the index, when it differs
//! from `HEAD`, and one for the working tree, when it differs from the index.
//! Once the rebase finishes or is aborted, the WIP commits are reset, restoring
//! staged changes to the index and unstaged changes to the working tree.
//!
//! No state is stored outside git: the rebase state lives in git's rebase
//! directory and the WIP commits live on the branch.
//! Because reapplying uncommitted changes is a normal commit replay, conflicts
//! there are resolved the same way as any other commit, and manual `git rebase
//! --continue` or `--abort` runs leave the repository in a state the next call
//! can settle.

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

/// Trailer marking the WIP commit that carries uncommitted changes across a
/// rebase.
const WIP_TRAILER: &str = "Jp-Rebase-Wip: true";

const WIP_SUBJECT: &str = "WIP: uncommitted changes set aside by git_rebase";

const STAGED_SUBJECT: &str = "WIP: staged changes set aside by git_rebase";

/// `diff3` adds the common ancestor to each conflict, showing what each side
/// changed rather than only where they ended up.
const CONFLICT_STYLE: [&str; 2] = ["-c", "merge.conflictStyle=diff3"];

/// Sequence editor used when a `todo` is provided.
///
/// Git invokes this command via `sh` with the path to its generated todo file
/// appended, overwriting it with the script in [`TODO_VARIABLE`].
const SEQUENCE_EDITOR: &str = "printf '%s' \"$JP_REBASE_TODO\" >";

const TODO_VARIABLE: &str = "JP_REBASE_TODO";

/// Action to perform in a `git_rebase` call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RebaseAction {
    /// Replay the current branch commits onto an upstream.
    #[default]
    Start,

    /// Commit resolved conflicts and continue the rebase.
    Continue,

    /// Skip the stopped commit and replay the remaining commits.
    Skip,

    /// Abort the rebase and restore the branch and uncommitted changes.
    Abort,
}

/// Arguments that apply only when starting a rebase.
#[derive(Debug, Default)]
pub(crate) struct RebaseRequest {
    /// Revision whose descendants are replayed.
    pub upstream: Option<String>,

    /// Target revision to replay onto when different from `upstream`.
    pub onto: Option<String>,

    /// Explicit commit actions, when rewriting commits during the rebase.
    pub todo: Option<Vec<TodoEntry>>,
}

impl RebaseRequest {
    fn validate(&self, action: RebaseAction) -> Result<(), String> {
        let starting = action == RebaseAction::Start;
        if !starting && (self.upstream.is_some() || self.onto.is_some() || self.todo.is_some()) {
            return Err("`upstream`, `onto`, and `todo` only apply when starting a rebase.".into());
        }
        if starting && self.upstream.is_none() {
            return Err("Starting a rebase requires `upstream`.".into());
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

/// Structured result of a `git_rebase` call.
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

/// Return command streams unless the command succeeded with no output.
fn non_empty_streams(output: &ProcessOutput) -> Option<Streams> {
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
        // `--continue` opens an editor for the commit message; `true` keeps the
        // existing message without blocking on an interactive editor.
        ("GIT_EDITOR", "true"),
        // Prevent git from prompting for credentials on the terminal, which JP
        // owns. Credential helpers and SSH agents still work.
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
    if let Err(message) = request.validate(action) {
        return error(message);
    }

    let paths = repo.rebase_paths()?;
    match action {
        RebaseAction::Start => start(repo, &paths, request, fetch),
        RebaseAction::Continue | RebaseAction::Skip => resume(repo, &paths, action),
        RebaseAction::Abort => abort(repo, &paths),
    }
}

fn start<R: ProcessRunner>(
    repo: &Repo<'_, R>,
    paths: &RebasePaths,
    request: &RebaseRequest,
    fetch: bool,
) -> ToolResult {
    if paths.in_progress() {
        return error("A rebase is already in progress. Continue, skip, or abort it first.");
    }
    // Committing the index into a WIP commit would discard pending operation
    // state or commit conflict markers.
    if let Some(operation) = paths.other_operation() {
        return error(format!(
            "A {operation} is in progress. Commit or abort it before starting a rebase."
        ));
    }
    let unmerged = repo.unmerged()?;
    if !unmerged.is_empty() {
        return error(format!(
            "Unresolved conflicts remain in: {}. Resolve them before starting a rebase.",
            unmerged.join(", ")
        ));
    }

    let mut report = Report::default();
    if fetch {
        let revisions = [request.upstream.as_deref(), request.onto.as_deref()];
        report.fetches = match fetch_remotes(repo, &revisions)? {
            Ok(fetches) => fetches,
            Err(message) => return error(message),
        };
    }

    // Resolved once, before the WIP commits move `HEAD`, so a revision such as
    // `HEAD~2` names the same commit for the todo and for git.
    let mut resolved = vec![];
    for revision in [request.upstream.as_deref(), request.onto.as_deref()] {
        let Some(revision) = revision else {
            resolved.push(None);
            continue;
        };
        let Some(sha) = repo.resolve_commit(revision)? else {
            return error(format!("`{revision}` is not a commit."));
        };
        resolved.push(Some(sha));
    }
    let [Some(upstream), onto] = &resolved[..] else {
        return error("Starting a rebase requires `upstream`.");
    };
    let onto = onto.as_deref();
    let base = onto.unwrap_or(upstream);

    // Disable rename detection so upstream renames report their destination
    // as an addition; checkout overwrites an ignored file at that path too.
    let added = split_nul_terminated(&repo.output(&[
        "diff",
        "--no-renames",
        "--name-only",
        "--diff-filter=A",
        "-z",
        "HEAD",
        base,
        "--",
    ])?);
    let ignored = ignored_paths(repo, &added)?;
    if !ignored.is_empty() {
        return error(format!(
            "The rebase would overwrite local ignored files added by the upstream: {}. Move or \
             remove them first.",
            ignored.join(", ")
        ));
    }

    // Build the todo before creating the WIP commits so they are not required
    // in the user-supplied todo list.
    let script = match &request.todo {
        Some(entries) => match build_todo_script(repo, upstream, entries)? {
            Ok((script, already_upstream)) => {
                report.already_upstream = already_upstream;
                Some(script)
            }
            Err(message) => return error(message),
        },
        None => None,
    };

    let wips = commit_wip_changes(repo, &added)?;

    let mut args = CONFLICT_STYLE.to_vec();
    // Reworded entries reference `commit-tree` copies instead of the original commits.
    args.extend(["-c", "rebase.missingCommitsCheck=ignore"]);
    // Drop commits that become empty, including the WIP commit if the upstream
    // already contains the same changes. Without `--reapply-cherry-picks`, git
    // skips a WIP commit whose patch matches an earlier upstream commit, even
    // when a later upstream commit reverted that change.
    args.extend([
        "rebase",
        "--no-autostash",
        "--reapply-cherry-picks",
        "--empty=drop",
    ]);
    let script = script.map(|mut script| {
        for wip in &wips {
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
    report.rebase = non_empty_streams(&output);

    if output.success() || paths.in_progress() {
        return settle(repo, paths, report);
    }

    // Git refused to start (for example, a `pre-rebase` hook rejected it), so
    // HEAD is still on the WIP commit and needs to be restored.
    restore_wip_changes(repo)?;
    report.render("The rebase did not start; see git's output.")
}

/// Continue or skip a stopped rebase, or settle one finished outside this tool.
fn resume<R: ProcessRunner>(
    repo: &Repo<'_, R>,
    paths: &RebasePaths,
    action: RebaseAction,
) -> ToolResult {
    if !paths.in_progress() {
        // Rebase was finished manually, leaving the WIP commit at HEAD to reset.
        if repo.is_wip("HEAD")? {
            return settle(repo, paths, Report::default());
        }
        return error("No rebase in progress.");
    }

    let flag = if action == RebaseAction::Skip {
        if repo.is_stopped_on_wip()? {
            return error(
                "The rebase stopped while reapplying uncommitted changes; skipping would discard \
                 them. Resolve the conflicts and continue, or abort.",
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
        rebase: non_empty_streams(&output),
        ..Report::default()
    };
    settle(repo, paths, report)
}

fn abort<R: ProcessRunner>(repo: &Repo<'_, R>, paths: &RebasePaths) -> ToolResult {
    let mut report = Report::default();
    if paths.in_progress() {
        let output = repo.run(&["rebase", "--abort"])?;
        report.rebase = non_empty_streams(&output);
        if !output.success() {
            return report.render("Aborting the rebase failed; see git's output.");
        }
    } else if !repo.is_wip("HEAD")? {
        return error("No rebase in progress.");
    }

    restore_wip_changes(repo)?;
    report.render(
        "The rebase was aborted. The branch is restored to its pre-rebase commit, and any \
         uncommitted changes are restored.",
    )
}

/// Inspect repository state after a rebase command and render the report.
fn settle<R: ProcessRunner>(
    repo: &Repo<'_, R>,
    paths: &RebasePaths,
    mut report: Report,
) -> ToolResult {
    if !paths.in_progress() {
        if restore_wip_changes(repo)? {
            return report.render(
                "The rebase is complete. Uncommitted changes have been restored in the working \
                 tree and index.",
            );
        }
        return report.render("The rebase is complete.");
    }

    // Git's own output already names conflicting paths, so treat a failure to
    // list unmerged paths as empty rather than hiding git's output.
    report.conflicts = repo.unmerged().unwrap_or_default();

    if repo.is_stopped_on_wip()? {
        return report.render(
            "All branch commits are replayed, but reapplying the uncommitted changes conflicted. \
             Resolve each path with `git_resolve` (`ours` is the rebased branch, `theirs` is the \
             uncommitted changes), then continue.",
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
    if paths.has_wip_commit(repo)? {
        outcome.push_str(
            " Uncommitted changes are carried in WIP commits at the end of the rebase and will be \
             restored when it finishes.",
        );
    }

    report.render(outcome)
}

/// Commit uncommitted changes as WIP commits on top of `HEAD`.
///
/// The index is committed first, when it differs from `HEAD`, so staged content
/// survives even where the working tree no longer has it.
/// The working tree is committed next, when it differs from the index.
///
/// Returns the WIP commit SHAs (oldest first), or an empty vector when the
/// working tree and index match `HEAD`.
/// Untracked files are excluded unless they appear in `added` (paths added by
/// the target commit), which checkout would otherwise refuse to overwrite.
/// The commits are created directly via `commit-tree`, bypassing hooks and
/// signing.
fn commit_wip_changes<R: ProcessRunner>(
    repo: &Repo<'_, R>,
    added: &[String],
) -> crate::Result<Vec<String>> {
    // Against the index, an intent-to-add file is all added lines.
    let intent_to_add =
        split_nul_terminated(&repo.output(&["diff", "--name-only", "--diff-filter=A", "-z"])?);
    let untracked = split_nul_terminated(&repo.output(&[
        "ls-files",
        "--others",
        "--exclude-standard",
        "-z",
    ])?);

    let head = repo.output(&["rev-parse", "HEAD", "HEAD^{tree}"])?;
    let (Some(head), Some(head_tree)) = (head.lines().next(), head.lines().nth(1)) else {
        return Err("git rev-parse printed fewer revisions than asked for".into());
    };

    let mut wips = vec![];
    let mut parent = (head.to_owned(), head_tree.to_owned());
    let index_tree = repo.output(&["write-tree"])?;
    if index_tree.trim() != parent.1 {
        let message = format!("{STAGED_SUBJECT}\n\n{WIP_TRAILER}\n");
        let wip = repo.commit_tree(index_tree.trim(), &[&parent.0], &message, &[])?;
        parent = (wip.clone(), index_tree.trim().to_owned());
        wips.push(wip);
    }

    repo.output(&["add", "--update"])?;
    let new: Vec<&str> = intent_to_add
        .iter()
        .chain(untracked.iter().filter(|path| added.contains(path)))
        .map(String::as_str)
        .collect();
    if !new.is_empty() {
        repo.output(&literal_pathspec_args(&["add"], &new))?;
    }

    let tree = repo.output(&["write-tree"])?;
    if tree.trim() != parent.1 {
        let message = format!("{WIP_SUBJECT}\n\n{WIP_TRAILER}\n");
        wips.push(repo.commit_tree(tree.trim(), &[&parent.0], &message, &[])?);
    }

    let Some(last) = wips.last() else {
        return Ok(wips);
    };
    repo.output(&[
        "update-ref",
        "-m",
        "git_rebase: set aside uncommitted changes",
        "HEAD",
        last,
        head,
    ])?;

    Ok(wips)
}

/// Reset any WIP commits at `HEAD`, restoring staged changes to the index,
/// unstaged changes to the working tree, and newly added files as
/// intent-to-add.
///
/// Returns `true` if at least one WIP commit was reset.
fn restore_wip_changes<R: ProcessRunner>(repo: &Repo<'_, R>) -> crate::Result<bool> {
    let mut count = 0;
    let mut staged = None;
    while let Some(kind) = repo.wip_kind(&format!("HEAD~{count}"))? {
        if kind == WipKind::Staged {
            staged = Some(count);
        }
        count += 1;
    }
    if count == 0 {
        return Ok(false);
    }

    let base = repo
        .resolve_commit(&format!("HEAD~{count}"))?
        .ok_or("the commit below the WIP commits is missing")?;
    let Some(staged) = staged else {
        repo.output(&["reset", "--quiet", "--mixed", "-N", &base])?;
        return Ok(true);
    };

    // The index takes the staged commit's tree, the working tree keeps the
    // rest, and `HEAD` then moves to the base without touching either.
    let staged = repo
        .resolve_commit(&format!("HEAD~{staged}"))?
        .ok_or("the staged WIP commit is missing")?;
    repo.output(&["reset", "--quiet", "--mixed", "-N", &staged])?;
    repo.output(&["reset", "--quiet", "--soft", &base])?;
    Ok(true)
}

/// Return the subset of `paths` that exist in the working tree as git-ignored
/// files, which checkout would overwrite.
fn ignored_paths<R: ProcessRunner>(
    repo: &Repo<'_, R>,
    paths: &[String],
) -> crate::Result<Vec<String>> {
    let present: Vec<&str> = paths
        .iter()
        .filter(|path| repo.root.join(path).symlink_metadata().is_ok())
        .map(String::as_str)
        .collect();
    if present.is_empty() {
        return Ok(vec![]);
    }

    let command = [
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "-z",
    ];
    Ok(split_nul_terminated(
        &repo.output(&literal_pathspec_args(&command, &present))?,
    ))
}

/// Validate `entries` against the branch and render an interactive rebase todo
/// script.
///
/// Returns the script and the list of commits skipped because the upstream
/// already contains their changes, or a user-facing error message.
fn build_todo_script<R: ProcessRunner>(
    repo: &Repo<'_, R>,
    upstream: &str,
    entries: &[TodoEntry],
) -> crate::Result<Result<(String, Vec<String>), String>> {
    // Interactive todo lines cannot represent merges, so edits made only in a
    // merge resolution would be silently dropped.
    let merges = repo.commits(&["--merges", &format!("{upstream}..HEAD")])?;
    if !merges.is_empty() {
        let merges: Vec<String> = merges.iter().map(BranchCommit::describe).collect();
        return Ok(Err(format!(
            "The commits being replayed include merge commits, which `todo` cannot preserve: {}.",
            merges.join(", ")
        )));
    }

    let branch = repo.commits(&["--no-merges", &format!("{upstream}..HEAD")])?;
    // Match git's replay set: omit commits whose changes are already upstream.
    let replayed = repo.commits(&[
        "--no-merges",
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
        let Some(sha) = repo.resolve_commit(&entry.commit)? else {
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
            Some(message) => repo.copy_commit_with_message(&line.commit, message)?,
            None => line.commit.clone(),
        };
        script.push_str(&line.render(&commit));
        script.push('\n');
    }

    Ok(Ok((script, todo.already_upstream)))
}

/// Build `git --literal-pathspecs <command> -- <paths>` so paths are never
/// interpreted as pathspec globs.
fn literal_pathspec_args<'a>(command: &[&'a str], paths: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["--literal-pathspecs"];
    args.extend(command);
    args.push("--");
    args.extend(paths);
    args
}

fn split_nul_terminated(output: &str) -> Vec<String> {
    output
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Fetch the remotes referenced by `revisions`.
///
/// Returns each remote's fetch output, or an error message for the first failed
/// fetch.
fn fetch_remotes<R: ProcessRunner>(
    repo: &Repo<'_, R>,
    revisions: &[Option<&str>],
) -> crate::Result<Result<Vec<Fetched>, String>> {
    let remotes = repo.output(&["remote"])?;
    let remotes: Vec<String> = remotes.lines().map(str::to_owned).collect();

    let mut fetches = vec![];
    for remote in matching_remotes(revisions, &remotes) {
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

/// Return the configured remotes referenced by `revisions`, deduplicated in
/// argument order.
///
/// A revision matches the remote whose `<name>/` prefix is longest (for
/// example, `origin/main~2` matches `origin`).
/// Local branches and raw commit hashes match no remote.
fn matching_remotes<'a>(revisions: &[Option<&str>], remotes: &'a [String]) -> Vec<&'a str> {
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

/// Which changes a WIP commit carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WipKind {
    /// The index, committed before the working tree.
    Staged,

    /// The working tree, on top of the index.
    Unstaged,
}

/// Paths where git stores in-progress operation state for this worktree.
struct RebasePaths {
    rebase_merge: Utf8PathBuf,
    rebase_apply: Utf8PathBuf,
    merge_head: Utf8PathBuf,
    cherry_pick_head: Utf8PathBuf,
    revert_head: Utf8PathBuf,
    sequencer: Utf8PathBuf,
}

impl RebasePaths {
    fn in_progress(&self) -> bool {
        self.rebase_merge.exists() || self.rebase_apply.exists()
    }

    /// Return the name of a merge, cherry-pick, or revert in progress.
    fn other_operation(&self) -> Option<&'static str> {
        if self.merge_head.exists() {
            Some("merge")
        } else if self.cherry_pick_head.exists() {
            Some("cherry-pick")
        } else if self.revert_head.exists() {
            Some("revert")
        } else if self.sequencer.exists() {
            Some("cherry-pick or revert")
        } else {
            None
        }
    }

    /// Return `true` if the branch's original `HEAD` is a WIP commit.
    fn has_wip_commit<R: ProcessRunner>(&self, repo: &Repo<'_, R>) -> crate::Result<bool> {
        let orig_head = match fs::read_to_string(self.rebase_merge.join("orig-head")) {
            Ok(sha) => sha,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };

        repo.is_wip(orig_head.trim())
    }
}

/// Repository handle bundling the root path, process runner, and git
/// environment.
struct Repo<'a, R> {
    root: &'a Utf8Path,
    runner: &'a R,
    env: &'a [(&'a str, &'a str)],
}

impl<R: ProcessRunner> Repo<'_, R> {
    fn run(&self, args: &[&str]) -> io::Result<ProcessOutput> {
        self.runner.run_with_env("git", args, self.root, self.env)
    }

    /// Run git with `extra` environment variables appended to the default
    /// environment.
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

    /// Resolve `revision` to a full commit SHA, or `None` if it does not name a
    /// commit.
    fn resolve_commit(&self, revision: &str) -> crate::Result<Option<String>> {
        let revision = format!("{revision}^{{commit}}");
        let output = self.run(&["rev-parse", "--verify", "--quiet", &revision])?;
        Ok(output.success().then(|| output.stdout.trim().to_owned()))
    }

    /// Return `true` if `revision` names a WIP commit carrying uncommitted
    /// changes.
    ///
    /// Returns `false` when `revision` does not resolve to a commit (such as
    /// `HEAD~1` on a root commit).
    fn is_wip(&self, revision: &str) -> crate::Result<bool> {
        Ok(self.wip_kind(revision)?.is_some())
    }

    /// Return the [`WipKind`] of `revision`, or `None` if it is not a WIP
    /// commit or does not resolve to a commit.
    fn wip_kind(&self, revision: &str) -> crate::Result<Option<WipKind>> {
        let Some(sha) = self.resolve_commit(revision)? else {
            return Ok(None);
        };
        let message = self.output(&["log", "-1", "--format=%B", &sha])?;
        if !message.lines().any(|line| line == WIP_TRAILER) {
            return Ok(None);
        }

        let kind = if message.lines().next() == Some(STAGED_SUBJECT) {
            WipKind::Staged
        } else {
            WipKind::Unstaged
        };
        Ok(Some(kind))
    }

    /// Return `true` if the rebase stopped while replaying a WIP commit.
    fn is_stopped_on_wip(&self) -> crate::Result<bool> {
        self.is_wip("REBASE_HEAD")
    }

    /// Create a commit from `tree`, `parents`, and `message`, returning its
    /// SHA.
    ///
    /// Passes `message` on standard input so no shell interprets it, and
    /// appends `extra` to the default environment.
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

    /// Create a copy of `commit` with the same tree, parents, and author
    /// metadata, replacing its commit message with `message`.
    ///
    /// The copy is referenced only by the todo script until replayed, and
    /// survives `git gc`'s default two-week grace period for unreachable
    /// objects.
    fn copy_commit_with_message(&self, commit: &str, message: &str) -> crate::Result<String> {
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

    fn rebase_paths(&self) -> crate::Result<RebasePaths> {
        let output = self.output(&[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "rebase-merge",
            "--git-path",
            "rebase-apply",
            "--git-path",
            "MERGE_HEAD",
            "--git-path",
            "CHERRY_PICK_HEAD",
            "--git-path",
            "REVERT_HEAD",
            "--git-path",
            "sequencer",
        ])?;
        let mut lines = output.lines().map(Utf8PathBuf::from);
        let mut next = || {
            lines
                .next()
                .ok_or("git rev-parse printed fewer paths than asked for")
        };

        Ok(RebasePaths {
            rebase_merge: next()?,
            rebase_apply: next()?,
            merge_head: next()?,
            cherry_pick_head: next()?,
            revert_head: next()?,
            sequencer: next()?,
        })
    }

    /// Return commits matched by `git log <selection>`, oldest first.
    fn commits(&self, selection: &[&str]) -> crate::Result<Vec<BranchCommit>> {
        let mut args = vec!["log", "--reverse", "--format=%H%x09%s"];
        args.extend(selection);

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
