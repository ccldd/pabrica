//! Runs `claude --resume` or a shell in a pseudo-terminal (portable-pty). Owned by stream S7.

use std::path::PathBuf;

pub use pabrica_core::PtySize;

#[derive(Clone, Debug, PartialEq)]
pub struct PtySpec {
    /// `claude` or the user's shell.
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub size: PtySize,
    pub env: Vec<(String, String)>,
}

pub struct PtyHandle {
    pub output: flume::Receiver<Vec<u8>>,
    pub input: flume::Sender<PtyInput>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PtyInput {
    Bytes(Vec<u8>),
    Resize(PtySize),
    Kill,
}

#[derive(Debug, thiserror::Error)]
pub enum PtyError {
    #[error("could not open a pty: {0}")]
    Open(String),
    #[error("could not spawn {program}: {message}")]
    Spawn { program: String, message: String },
}
