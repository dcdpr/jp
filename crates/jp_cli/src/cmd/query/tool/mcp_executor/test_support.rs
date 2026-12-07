//! A shorter way to start the execution path, for other modules' tests.

use std::sync::Arc;

use camino::Utf8PathBuf;
use jp_config::conversation::tool::ToolsConfig;
use jp_mcp::{
    Client,
    server::{CommandPlugins, builtin::BuiltinExecutors, http::EndpointError},
};
use jp_process::ProcessRunner;
use jp_tool::{InvocationContext, ToolDefinition};
use serde_json::Map;

use crate::{
    access::approvals::ApprovalStore,
    cmd::query::tool::mcp_executor::{ExecutionOwner, TerminalExecutorSource},
};

impl TerminalExecutorSource {
    /// Start the execution path with no command plugins and no
    /// provider-supplied description hints.
    pub(crate) async fn start(
        builtins: BuiltinExecutors,
        runner: Arc<dyn ProcessRunner>,
        definitions: &[ToolDefinition],
        tools: &ToolsConfig,
        approvals: Arc<ApprovalStore>,
        invocation: InvocationContext,
        upstream: &Client,
        root: Utf8PathBuf,
    ) -> Result<(Self, ExecutionOwner), EndpointError> {
        Self::start_with_metadata(
            builtins,
            runner,
            CommandPlugins::default(),
            definitions,
            tools,
            approvals,
            invocation,
            upstream,
            root,
            Map::new(),
        )
        .await
    }
}
