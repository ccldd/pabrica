//! pabrica-agents: the Claude Code session driver, context and model policy, and the PTY.
//!
//! `pty.rs` belongs to stream S7; every other file to S6. See `docs/specs/agents-claude.md`
//! and `docs/specs/terminal.md`.

mod context;
mod driver;
mod model;
mod prompt;
mod pty;
mod session;
mod stream;

pub use context::*;
pub use driver::*;
pub use pty::*;
