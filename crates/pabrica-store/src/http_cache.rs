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

/// Cache keys of fetched images start with this, so they can be capped apart from API bodies.
pub const IMAGE_KEY_PREFIX: &str = "image ";

/// The most bytes of images the cache keeps (200 MB).
pub const IMAGE_CACHE_BYTES: i64 = 200 * 1024 * 1024;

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

    /// Stores an entry. Images (keys starting [`IMAGE_KEY_PREFIX`]) are capped at
    /// [`IMAGE_CACHE_BYTES`] in all, least recently used out first.
    pub fn cache_put(&self, key: &str, e: &CacheEntry) -> Result<(), StoreError> {
        self.cache_put_capped(key, e, IMAGE_CACHE_BYTES)
    }

    /// [`cache_put`](Self::cache_put) with the image cap given.
    pub fn cache_put_capped(&self, key: &str, e: &CacheEntry, cap: i64) -> Result<(), StoreError> {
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
            if key.starts_with(IMAGE_KEY_PREFIX) {
                // Keeps the newest images that fit in `cap`; the one just stored goes last.
                tx.prepare_cached(
                    "DELETE FROM http_cache WHERE key IN (
                       SELECT key FROM (
                         SELECT key, SUM(length(body)) OVER (
                           ORDER BY key = ?1 DESC, used_at DESC, key) AS running
                         FROM http_cache WHERE substr(key, 1, ?2) = ?3)
                       WHERE running > ?4)",
                )?
                .execute((
                    key,
                    IMAGE_KEY_PREFIX.len() as i64,
                    IMAGE_KEY_PREFIX,
                    cap,
                ))?;
            }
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
