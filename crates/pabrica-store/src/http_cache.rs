//! The HTTP cache the integrations read through. Owned by stream S1.

use pabrica_core::Timestamp;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheEntry {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub body: Vec<u8>,
    pub fetched_at: Timestamp,
}

pub trait HttpCache: Send + Sync {
    fn get(&self, key: &str) -> Option<CacheEntry>;
    fn put(&self, key: &str, entry: CacheEntry);
}
