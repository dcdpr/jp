//! Workspace scaffolding for `jp review`: tool definitions (`jp review tools
//! init`), pass and delegation configs (`jp review init`), and version control
//! comparisons (`jp review init --vcs`).
//!
//! Existing files with different contents are overwritten only when git can
//! restore them or when `--force` is passed (see [`overwrite`]).

use camino::Utf8Path;
use tool_definitions::Definitions;

use crate::{Output, Vcs};

/// The tool definitions this plugin ships.
pub(crate) const DEFINITIONS: Definitions = Definitions {
    plugin: "review",
    files: &[
        ("apply.toml", include_str!("../tools/apply.toml")),
        ("comment.toml", include_str!("../tools/comment.toml")),
        ("diff.toml", include_str!("../tools/diff.toml")),
        ("move.toml", include_str!("../tools/move.toml")),
        ("propose.toml", include_str!("../tools/propose.toml")),
        ("rename.toml", include_str!("../tools/rename.toml")),
        ("reply.toml", include_str!("../tools/reply.toml")),
        ("show.toml", include_str!("../tools/show.toml")),
        ("start.toml", include_str!("../tools/start.toml")),
    ],
    offers: None,
};

/// The file `jp review init` writes.
pub(crate) const CONFIG_FILE: &str = "review.toml";

/// What `jp review init` writes into [`CONFIG_FILE`].
pub(crate) const CONFIG: &str = include_str!("../config/review.toml");

/// The file `jp review init` writes for delegated reviews.
pub(crate) const DELEGATE_FILE: &str = "delegate.toml";

/// What `jp review init` writes into [`DELEGATE_FILE`].
pub(crate) const DELEGATE: &str = include_str!("../config/delegate.toml");

/// Filename written by `jp review init --vcs`.
pub(crate) const COMPARISONS_FILE: &str = "comparisons.toml";

/// Template written to [`COMPARISONS_FILE`] by `jp review init --vcs git`.
pub(crate) const GIT_COMPARISONS: &str = include_str!("../config/comparisons-git.toml");

/// Write the tool definitions into `dir`, creating it if needed.
pub(crate) fn tools_init(dir: &Utf8Path, force: bool) -> Result<Output, String> {
    DEFINITIONS.init(dir, force).map(Output::from)
}

/// Write [`CONFIG_FILE`] and [`DELEGATE_FILE`] into `dir`, creating `dir` if
/// needed.
/// When `vcs` is set, also write [`COMPARISONS_FILE`].
pub(crate) fn init(dir: &Utf8Path, force: bool, vcs: Option<Vcs>) -> Result<Output, String> {
    let mut command = format!("jp review init {dir}");
    let mut files = vec![(CONFIG_FILE, CONFIG), (DELEGATE_FILE, DELEGATE)];
    if let Some(Vcs::Git) = vcs {
        command.push_str(" --vcs git");
        files.push((COMPARISONS_FILE, GIT_COMPARISONS));
    }
    let written = overwrite::write(dir, &files, &command, force)?;

    let mut text = String::new();
    for (path, written) in &written {
        text.push_str(&format!("{written} {path}\n"));
    }
    text.push_str(
        "Add `review.toml` to `plugins.command.review.options.cfg`, the way `--cfg` takes it, for \
         passes to run under it, and `delegate.toml` to the `cfg` of each profile under \
         `plugins.command.review.options.delegate.profiles`.\n",
    );
    if vcs.is_some() {
        text.push_str(
            "Extend `comparisons.toml` from your workspace configuration to use its comparisons \
             with `jp review start --compare`.\n",
        );
    }

    Ok(text.into())
}

#[cfg(test)]
#[path = "definitions_tests.rs"]
mod tests;
