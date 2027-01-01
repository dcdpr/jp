//! Workspace scaffolding for `jp review`: tool definitions (`jp review tools
//! init`) and the configurations passes and delegated reviews run under (`jp
//! review init`).
//!
//! Existing files with different contents are overwritten only when git can
//! restore them or when `--force` is passed (see [`overwrite`]).

use camino::Utf8Path;
use tool_definitions::Definitions;

use crate::Output;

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

/// Write the tool definitions into `dir`, creating it if needed.
pub(crate) fn tools_init(dir: &Utf8Path, force: bool) -> Result<Output, String> {
    DEFINITIONS.init(dir, force).map(Output::from)
}

/// Write [`CONFIG_FILE`] and [`DELEGATE_FILE`] into `dir`, creating it if
/// needed.
pub(crate) fn init(dir: &Utf8Path, force: bool) -> Result<Output, String> {
    let command = format!("jp review init {dir}");
    let files = [(CONFIG_FILE, CONFIG), (DELEGATE_FILE, DELEGATE)];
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

    Ok(text.into())
}

#[cfg(test)]
#[path = "definitions_tests.rs"]
mod tests;
