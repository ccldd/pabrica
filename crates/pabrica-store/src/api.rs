//! The async store interface the engine uses. Owned by stream S1.

use async_trait::async_trait;
use chrono::Utc;
use pabrica_core::{
    AgentEventRecord, BoardFilter, Row, SearchHit, SearchQuery, Session, SessionId, Task,
};

use crate::Store;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("stored data is not valid: {0}")]
    Json(#[from] serde_json::Error),
    #[error("the database is version {found}, newer than this build ({supported}); update pabrica")]
    TooNew { found: u32, supported: u32 },
    #[error("not found: {0}")]
    NotFound(String),
    #[error("{0}")]
    Other(String),
}

/// The original async surface. [`Store`] has the full, synchronous API; prefer calling it
/// from a blocking task. These methods run inline: each is one short SQLite call.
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

#[async_trait]
impl StoreApi for Store {
    /// Rows in board order with their tasks. Only `include_closed` applies here; the engine
    /// runs the full filter over `BoardSource::snapshot`.
    async fn board(&self, filter: &BoardFilter) -> Result<Vec<(Row, Vec<Task>)>, StoreError> {
        let data = self.load_board(filter.include_closed)?;
        Ok(data
            .rows
            .into_iter()
            .map(|row| {
                let tasks = data
                    .tasks
                    .iter()
                    .filter(|t| t.row_id == row.id)
                    .cloned()
                    .collect();
                (row, tasks)
            })
            .collect())
    }

    async fn upsert_row(&self, row: &Row) -> Result<(), StoreError> {
        Store::upsert_row(self, row)
    }

    async fn upsert_task(&self, task: &Task) -> Result<(), StoreError> {
        Store::upsert_task(self, task)
    }

    async fn upsert_session(&self, s: &Session) -> Result<(), StoreError> {
        Store::upsert_session(self, s)
    }

    async fn append_session_event(
        &self,
        id: &SessionId,
        ev: &AgentEventRecord,
    ) -> Result<(), StoreError> {
        Store::append_session_event(self, id, ev)
    }

    async fn mark_event_seen(&self, key: &str) -> Result<bool, StoreError> {
        Store::mark_event_seen(self, key, Utc::now())
    }

    async fn search(&self, q: &SearchQuery) -> Result<Vec<SearchHit>, StoreError> {
        Store::search(self, q, Utc::now())
    }
}
