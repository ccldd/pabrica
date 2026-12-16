//! Theme files: loading, `extends`, saving and watching. Owned by stream S2.
//!
//! The resolved `Theme` type lives in pabrica-core because the protocol carries it.

use std::path::PathBuf;

pub use pabrica_core::theme::*;

#[derive(Debug, thiserror::Error)]
pub enum ThemeError {
    #[error("no theme named {0}")]
    NotFound(String),
    #[error("theme {name} does not parse: {message}")]
    Parse { name: String, message: String },
    #[error("theme `extends` forms a cycle: {0}")]
    Cycle(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Debug)]
pub enum ThemeChange {
    /// A theme file was added, changed or removed.
    Files,
    /// The named theme's file changed.
    Theme(String),
}

pub trait ThemeApi: Send + Sync {
    fn list(&self) -> Vec<ThemeInfo>;
    /// Resolves `extends`.
    fn load(&self, name: &str) -> Result<Theme, ThemeError>;
    /// Writes `<slug>.yaml` in the themes folder.
    fn save(&self, theme: &Theme) -> Result<PathBuf, ThemeError>;
    fn watch(&self) -> flume::Receiver<ThemeChange>;
}
