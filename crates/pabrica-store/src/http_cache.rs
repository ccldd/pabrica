//! The HTTP cache the integrations read through. Owned by stream S1.

use chrono::Utc;
use pabrica_core::Timestamp;
use rusqlite::OptionalExtension;

use crate::sqlite::ms;
use crate::{Store, StoreError};

/// One cached response, replayed on a 304 so GitHub's rate limit is spared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheEntry {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub body: Vec<u8>,
    pub fetched_at: Timestamp,
}

/// Errors are logged, not returned: a cache miss is always a safe answer.
pub trait HttpCache: Send + Sync {
    fn get(&self, key: &str) -> Option<CacheEntry>;
    fn put(&self, key: &str, entry: CacheEntry);
}

impl Store {
    /// Reads a cache entry and marks it used, so upkeep keeps it.
    pub fn cache_get(&self, key: &str) -> Result<Option<CacheEntry>, StoreError> {
        self.write(|tx| {
            let entry = tx
                .prepare_cached(
                    "SELECT etag, last_modified, body, fetched_at FROM http_cache WHERE key = ?1",
                )?
                .query_row([key], |r| {
                    Ok(CacheEntry {
                        etag: r.get(0)?,
                        last_modified: r.get(1)?,
                        body: r.get(2)?,
                        fetched_at: r.get(3)?,
                    })
                })
                .optional()?;
            if entry.is_some() {
                tx.prepare_cached("UPDATE http_cache SET used_at = ?2 WHERE key = ?1")?
                    .execute((key, ms(Utc::now())))?;
            }
            Ok(entry)
        })
    }

    pub fn cache_put(&self, key: &str, e: &CacheEntry) -> Result<(), StoreError> {
        self.write(|tx| {
            tx.prepare_cached(
                "INSERT INTO http_cache(key, etag, last_modified, body, fetched_at, used_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(key) DO UPDATE SET etag = excluded.etag,
                   last_modified = excluded.last_modified, body = excluded.body,
                   fetched_at = excluded.fetched_at, used_at = excluded.used_at",
            )?
            .execute((
                key,
                e.etag.as_deref(),
                e.last_modified.as_deref(),
                e.body.as_slice(),
                e.fetched_at,
                ms(Utc::now()),
            ))?;
            Ok(())
        })
    }

    pub fn cache_delete(&self, key: &str) -> Result<bool, StoreError> {
        self.write(|tx| Ok(tx.execute("DELETE FROM http_cache WHERE key = ?1", [key])? == 1))
    }

    /// Empties the cache; returns how many entries were dropped.
    pub fn cache_clear(&self) -> Result<usize, StoreError> {
        self.write(|tx| Ok(tx.execute("DELETE FROM http_cache", [])?))
    }
}

impl HttpCache for Store {
    fn get(&self, key: &str) -> Option<CacheEntry> {
        self.cache_get(key)
            .inspect_err(|e| tracing::warn!(key, error = %e, "http cache read failed"))
            .ok()
            .flatten()
    }

    fn put(&self, key: &str, entry: CacheEntry) {
        if let Err(e) = self.cache_put(key, &entry) {
            tracing::warn!(key, error = %e, "http cache write failed");
        }
    }
}
