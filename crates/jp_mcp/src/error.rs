use std::path::PathBuf;

use crate::id::McpServerId;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Service error: {0}")]
    Service(#[from] rmcp::ServiceError),

    #[error("Server initialization timed out after {timeout_secs}s: {cmd}{stderr}")]
    InitializeTimeout {
        cmd: String,
        timeout_secs: u32,
        /// Pre-rendered tail of the server's stderr, including a leading
        /// newline and `stderr:` header when non-empty.
        /// Empty when the server produced no stderr output before the deadline.
        stderr: String,
    },

    #[error("MCP server {server} did not list its tools within {timeout_secs}s")]
    ListToolsTimeout {
        server: McpServerId,
        timeout_secs: u32,
    },

    #[error("Unknown tool: {0}")]
    UnknownTool(String),

    #[error("Unknown MCP server: {0}")]
    UnknownServer(McpServerId),

    #[error("Invalid tool choice: {0}, must be one of [auto, none, required, fn:<name>]")]
    UnknownToolChoice(String),

    #[error("Duplicate tool configured: {0}")]
    DuplicateTool(String),

    #[error("Missing environment variable: {0}")]
    MissingEnv(#[from] std::env::VarError),

    #[error("Checksum mismatch for server: {server} ({}), expected {expected}, got {got}", path.display())]
    ChecksumMismatch {
        server: String,
        path: PathBuf,
        expected: String,
        got: String,
    },

    #[error("Cannot spawn process: {cmd}, error: {error}")]
    CannotSpawnProcess {
        cmd: String,
        #[source]
        error: std::io::Error,
    },

    #[error("Server initialization error: {cmd}, error: {error}{stderr}")]
    InitializeError {
        cmd: String,
        error: String,
        /// Pre-rendered tail of the server's stderr, including a leading
        /// newline and `stderr:` header when non-empty.
        /// Empty when the server produced no stderr output before failing.
        stderr: String,
    },

    #[error("Cannot read file: {path}, error: {error}")]
    CannotReadFile {
        path: std::path::PathBuf,
        #[source]
        error: Box<dyn std::error::Error + Send + Sync>,
    },

    #[error(
        "MCP server {server} needs a bearer token in the environment variable {variable}, which \
         is unset or empty"
    )]
    MissingBearerToken {
        server: McpServerId,
        variable: String,
    },

    #[error("Invalid URL for MCP server {server}: {url}: {reason}")]
    InvalidUrl {
        server: McpServerId,
        url: String,
        reason: String,
    },

    #[error("Cannot locate binary: {path}, error: {error}")]
    CannotLocateBinary {
        path: std::path::PathBuf,
        #[source]
        error: Box<dyn std::error::Error + Send + Sync>,
    },
}
