//! pabrica-orchestrator: the engine loop, scheduler, workspaces and event-to-task wiring.
//!
//! Owned by stream S8. See `docs/specs/orchestrator.md`, `notifications.md` and `history.md`.

mod autostart;
mod clock;
mod engine;
mod events;
mod notifications;
mod notifier;
mod persist;
mod scheduler;
mod state;
mod workspace;

pub use autostart::*;
pub use clock::*;
pub use engine::*;
pub use notifier::*;
pub use persist::*;
pub use scheduler::*;
pub use workspace::*;
