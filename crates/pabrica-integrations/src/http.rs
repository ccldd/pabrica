//! A reqwest client that reads through the store's HTTP cache. Owned by stream S3.

use pabrica_core::Timestamp;

pub struct Cached<T> {
    pub value: T,
    pub from_cache: bool,
    pub fetched_at: Timestamp,
}

#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    #[error("status {status}: {body}")]
    Status { status: u16, body: String },
    #[error("request failed: {0}")]
    Request(#[from] reqwest::Error),
    #[error("bad response: {0}")]
    Decode(String),
}
