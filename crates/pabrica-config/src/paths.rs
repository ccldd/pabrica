//! Where config, data and the socket live; XDG rules on every OS. Owned by stream S2.

use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    /// Pipe name on Windows, socket path elsewhere. pabrica-api turns it into a socket name.
    pub socket: String,
}

/// Environment lookups, so tests can fake them.
pub trait Env {
    fn var(&self, key: &str) -> Option<String>;
    fn home_dir(&self) -> Option<PathBuf>;
}
