//! Execution contexts for workspaces other modules' tests construct.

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
}
