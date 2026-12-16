//! Tokens in the OS keystore, with an env-var fallback. Owned by stream S2.

use pabrica_core::SecretKey;

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("the keystore is unavailable: {0}")]
    Unavailable(String),
    #[error("{0}")]
    Other(String),
}

pub trait SecretStore: Send + Sync {
    fn get(&self, key: &SecretKey) -> Result<Option<String>, SecretError>;
    fn set(&self, key: &SecretKey, value: &str) -> Result<(), SecretError>;
    fn delete(&self, key: &SecretKey) -> Result<(), SecretError>;
}
