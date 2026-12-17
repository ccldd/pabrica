//! The processes the engine runs for agent sessions. The API server refuses token-less calls
//! from their descendants (see `docs/specs/agents-claude.md`).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use crate::ids::SessionId;

/// A set of processes an agent and everything it starts belong to: a Windows job object, a Unix
/// process group. Unlike the parent chain, it holds after an in-between process exits.
pub trait ProcessGroup: Send + Sync + std::fmt::Debug {
    /// True when process `pid` is in this group.
    fn contains(&self, pid: u32) -> bool;
}

#[derive(Clone, Debug)]
struct Entry {
    pid: u32,
    group: Option<Arc<dyn ProcessGroup>>,
}

/// Agent processes by session. Clones share one table.
#[derive(Clone, Debug, Default)]
pub struct AgentProcesses(Arc<Mutex<HashMap<SessionId, Entry>>>);

static SHARED: LazyLock<AgentProcesses> = LazyLock::new(AgentProcesses::default);

impl AgentProcesses {
    /// The one table of this process: the engine fills it, the API server reads it.
    pub fn shared() -> AgentProcesses {
        SHARED.clone()
    }

    /// Records the process id of `session`'s agent. Call once the process has started.
    pub fn insert(&self, session: SessionId, pid: u32) {
        self.insert_in(session, pid, None);
    }

    /// Records `session`'s agent process and the group it runs in, if it has one.
    pub fn insert_in(&self, session: SessionId, pid: u32, group: Option<Arc<dyn ProcessGroup>>) {
        self.lock().insert(session, Entry { pid, group });
    }

    /// Forgets `session`'s process. Call when it exits.
    pub fn remove(&self, session: &SessionId) {
        self.lock().remove(session);
    }

    /// Forgets process `pid`, whatever its session. For sessions whose processes come and go.
    pub fn remove_pid(&self, pid: u32) {
        self.lock().retain(|_, e| e.pid != pid);
    }

    /// The session whose agent process is `pid`, if any.
    pub fn session_of(&self, pid: u32) -> Option<SessionId> {
        self.lock()
            .iter()
            .find_map(|(s, e)| (e.pid == pid).then(|| s.clone()))
    }

    /// The session whose process group holds `pid`, if any. Asks the OS, so call off async code.
    pub fn session_containing(&self, pid: u32) -> Option<SessionId> {
        let groups: Vec<_> = self
            .lock()
            .iter()
            .filter_map(|(s, e)| e.group.clone().map(|g| (s.clone(), g)))
            .collect();
        groups
            .into_iter()
            .find_map(|(s, g)| g.contains(pid).then_some(s))
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SessionId, Entry>> {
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

    #[derive(Debug)]
    struct Members(Vec<u32>);

    impl ProcessGroup for Members {
        fn contains(&self, pid: u32) -> bool {
            self.0.contains(&pid)
        }
    }

    #[test]
    fn a_process_in_an_agents_group_belongs_to_that_session() {
        let a = AgentProcesses::default();
        a.insert("ses_plain".into(), 5);
        a.insert_in(
            "ses_job".into(),
            10,
            Some(Arc::new(Members(vec![10, 11, 12]))),
        );
        assert_eq!(a.session_containing(12), Some("ses_job".into()));
        assert_eq!(a.session_containing(5), None);
        a.remove_pid(10);
        assert_eq!(a.session_containing(12), None);
        assert_eq!(a.session_of(5), Some("ses_plain".into()));
    }
}
