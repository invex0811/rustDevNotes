//! DevNotes MCP server for Claude Code: `devnotes.exe mcp` serves the five
//! commands over stdio on top of the same local database as the window. It
//! never goes to the network; the window shows new cards within 2 seconds.

mod server;
pub mod tools;

use std::time::Duration;

use devnotes_store::Store;
use rmcp::ServiceExt;
use tokio::io::{AsyncRead, AsyncWrite};

pub use server::{DevNotesServer, INSTRUCTIONS};

#[derive(Debug, thiserror::Error)]
pub enum McpError {
    #[error("failed to start the async runtime: {0}")]
    Runtime(#[from] std::io::Error),
    #[error("MCP handshake failed: {0}")]
    Initialize(String),
    #[error("MCP server stopped with an error: {0}")]
    Serve(String),
}

/// Serves MCP over any byte stream until the client disconnects.
pub async fn serve<R, W>(store: Store, read: R, write: W) -> Result<(), McpError>
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    let running = DevNotesServer::new(store)
        .serve((read, write))
        .await
        .map_err(|err| McpError::Initialize(err.to_string()))?;
    let reason = running
        .waiting()
        .await
        .map_err(|err| McpError::Serve(err.to_string()))?;
    tracing::info!(?reason, "MCP client disconnected");
    Ok(())
}

/// Serves MCP on stdin and stdout; returns when the client closes stdin.
/// Nothing else may write to stdout meanwhile.
pub fn run_stdio(store: Store) -> Result<(), McpError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (stdin, stdout) = rmcp::transport::stdio();
    let result = runtime.block_on(serve(store, stdin, stdout));
    // A read of stdin that is still pending cannot be cancelled.
    runtime.shutdown_timeout(Duration::from_secs(1));
    result
}
