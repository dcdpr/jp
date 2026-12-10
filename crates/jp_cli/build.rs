use std::{path::PathBuf, process::Command};

fn main() {
    let pkg_version = env!("CARGO_PKG_VERSION");

    // One invocation, so the hash and date describe the same commit even if
    // `HEAD` moves while this script runs.
    let commit = git(&["log", "-1", "--format=%h %cs"]);

    let Some((hash, date)) = commit.as_deref().and_then(|line| line.split_once(' ')) else {
        // Not built from a git checkout (or git is missing). Without any
        // `rerun-if-changed` line, Cargo reruns this script when a file in the
        // package changes.
        println!("cargo:rustc-env=LONG_VERSION=v{pkg_version}");
        return;
    };

    for path in git_state_files() {
        println!("cargo:rerun-if-changed={}", path.display());
    }

    println!("cargo:rustc-env=LONG_VERSION=v{pkg_version}-{hash} ({date})");
}

/// Files whose modification signals that `HEAD` may point to another commit.
///
/// `HEAD` changes on checkout of another branch or a detached commit.
/// The reflog (`logs/HEAD`) is appended to on every move of `HEAD`, including
/// commits, resets, and pulls.
/// The branch ref and `packed-refs` cover repositories with the reflog
/// disabled.
///
/// Paths come from `git rev-parse --git-path`, which resolves per-worktree
/// files (`HEAD`, `logs/HEAD`) and shared files (refs, `packed-refs`) correctly
/// in linked worktrees.
/// Paths that don't exist are omitted, as Cargo treats a missing path as
/// changed and would rerun this script on every build.
fn git_state_files() -> Vec<PathBuf> {
    let mut names = vec![
        "HEAD".to_owned(),
        "logs/HEAD".to_owned(),
        "packed-refs".to_owned(),
    ];
    if let Some(branch) = git(&["symbolic-ref", "--quiet", "HEAD"]) {
        names.push(branch);
    }

    names
        .iter()
        .filter_map(|name| git(&["rev-parse", "--path-format=absolute", "--git-path", name]))
        .map(PathBuf::from)
        .filter(|path| path.exists())
        .collect()
}

/// Run git in the package directory and return its trimmed stdout, or `None` if
/// git fails or prints nothing.
fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8(output.stdout).ok()?;
    let stdout = stdout.trim();
    (!stdout.is_empty()).then(|| stdout.to_owned())
}
