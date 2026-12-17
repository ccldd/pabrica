//! The processes the engine runs for agent sessions. The API server refuses token-less calls
//! from their descendants (see `docs/specs/agents-claude.md`).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use crate::ids::SessionId;

/// Agent process ids by session. Clones share one table.
#[derive(Clone, Debug, Default)]
pub struct AgentProcesses(Arc<Mutex<HashMap<SessionId, u32>>>);

static SHARED: LazyLock<AgentProcesses> = LazyLock::new(AgentProcesses::default);

impl AgentProcesses {
    /// The one table of this process: the engine fills it, the API server reads it.
    pub fn shared() -> AgentProcesses {
        SHARED.clone()
    }

    /// Records the process id of `session`'s agent. Call once the process has started.
    pub fn insert(&self, session: SessionId, pid: u32) {
        self.lock().insert(session, pid);
    }

    /// Forgets `session`'s process. Call when it exits.
    pub fn remove(&self, session: &SessionId) {
        self.lock().remove(session);
    }

    /// The session whose agent process is `pid`, if any.
    pub fn session_of(&self, pid: u32) -> Option<SessionId> {
        self.lock()
            .iter()
            .find_map(|(s, p)| (*p == pid).then(|| s.clone()))
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SessionId, u32>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clones_share_one_table() {
        let a = AgentProcesses::default();
        let b = a.clone();
        a.insert("ses_1".into(), 42);
        assert_eq!(b.session_of(42), Some("ses_1".into()));
        assert_eq!(b.session_of(7), None);
        b.remove(&"ses_1".into());
        assert!(a.is_empty());
    }
}
