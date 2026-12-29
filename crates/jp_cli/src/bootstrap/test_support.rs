//! Execution contexts for workspaces other modules' tests construct.

use camino::Utf8Path;
use jp_workspace::Workspace;

use crate::bootstrap::{ExecutionContext, RootSource};

impl ExecutionContext {
    /// An execution context for a test-constructed workspace: as if `jp` was
    /// launched from the workspace root itself.
    pub(crate) fn for_workspace(workspace: &Workspace) -> Self {
        Self {
            launch_cwd: workspace.root().to_owned(),
            root: workspace.root().to_owned(),
            cwd_root: Some(workspace.root().to_owned()),
            child_cwd: None,
            source: RootSource::Cwd,
        }
    }

    /// Build an execution context for `workspace` as if `jp --workspace <root>`
    /// were launched from `launch_cwd` outside any workspace.
    pub(crate) fn for_workspace_from(workspace: &Workspace, launch_cwd: &Utf8Path) -> Self {
        Self {
            launch_cwd: launch_cwd.to_owned(),
            root: workspace.root().to_owned(),
            cwd_root: None,
            child_cwd: Some(workspace.root().to_owned()),
            source: RootSource::CliPath,
        }
    }
}
