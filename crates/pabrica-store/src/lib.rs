//! pabrica-store: SQLite, migrations, FTS5 search and the HTTP cache.
//!
//! Owned by stream S1. See `docs/specs/store-and-search.md`.

mod api;
mod http_cache;
mod migrations;
mod search;
mod sqlite;

pub use api::{StoreApi, StoreError};
pub use http_cache::{CacheEntry, HttpCache};
pub use sqlite::Store;
