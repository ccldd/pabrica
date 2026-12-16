//! The embedded terminal view (vt100). Owned by stream S7. See `docs/specs/terminal.md`.

mod grid;
mod keys;
mod view;

pub use view::{TerminalEvent, TerminalView};
