//! One git worktree and branch per row. Owned by stream S8.

use std::path::PathBuf;

use async_trait::async_trait;
use pabrica_config::RepoConfig;
use pabrica_core::Row;

#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    #[error("git failed: {0}")]
    Git(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

#[async_trait]
pub trait Workspaces: Send + Sync {
    async fn ensure(&self, row: &Row, repo: &RepoConfig) -> Result<PathBuf, WorkspaceError>;
    async fn remove(&self, row: &Row) -> Result<(), WorkspaceError>;
}
