//! The embedded terminal view (vt100). Owned by stream S7. See `docs/specs/terminal.md`.
// Nothing hosts the view until S11's detail pane embeds it; drop this then.
#![allow(dead_code, unused_imports)]

mod grid;
mod keys;
mod view;

pub use view::{TerminalEvent, TerminalView};
