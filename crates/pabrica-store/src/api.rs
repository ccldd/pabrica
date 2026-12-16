//! The async store interface the engine uses. Owned by stream S1.

use async_trait::async_trait;
use pabrica_core::{
    AgentEventRecord, BoardFilter, Row, SearchHit, SearchQuery, Session, SessionId, Task,
};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("the database is version {found}, newer than this build ({supported})")]
    TooNew { found: u32, supported: u32 },
    #[error("not found: {0}")]
    NotFound(String),
    #[error("the store thread has stopped")]
    Stopped,
    #[error("{0}")]
    Other(String),
}

/// One small method group per table; S1 adds the rest.
#[async_trait]
pub trait StoreApi: Send + Sync {
    async fn board(&self, filter: &BoardFilter) -> Result<Vec<(Row, Vec<Task>)>, StoreError>;
    async fn upsert_row(&self, row: &Row) -> Result<(), StoreError>;
    async fn upsert_task(&self, task: &Task) -> Result<(), StoreError>;
    async fn upsert_session(&self, s: &Session) -> Result<(), StoreError>;
    async fn append_session_event(
        &self,
        id: &SessionId,
        ev: &AgentEventRecord,
    ) -> Result<(), StoreError>;
    /// False if the key was already seen.
    async fn mark_event_seen(&self, key: &str) -> Result<bool, StoreError>;
    async fn search(&self, q: &SearchQuery) -> Result<Vec<SearchHit>, StoreError>;
}
