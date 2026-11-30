//! Fixtures shared by the tools' tests.

use camino::Utf8PathBuf;
use camino_tempfile::Utf8TempDir;
use jp_tool::{Action, Context};

/// A context for running a tool in `root`, with no access policy.
pub(crate) fn context(root: impl Into<Utf8PathBuf>) -> Context {
    Context {
        root: root.into(),
        action: Action::Run,
        access: None,
        workspace_id: "test".into(),
        conversation_id: "test".into(),
    }
}

/// A context for running a tool in a new temporary directory.
///
/// The directory is deleted when the returned `Utf8TempDir` is dropped.
pub(crate) fn temp_context() -> (Utf8TempDir, Context) {
    let dir = camino_tempfile::tempdir().unwrap();
    let ctx = context(dir.path());

    (dir, ctx)
}
