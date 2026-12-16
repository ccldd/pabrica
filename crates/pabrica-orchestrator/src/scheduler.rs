//! The pure scheduling pass. Owned by stream S8.

use pabrica_core::{Agent, AgentId, Row, Session, SessionId, Task, TaskId};

pub struct SchedInput<'a> {
    pub rows: &'a [Row],
    pub tasks: &'a [Task],
    pub agents: &'a [Agent],
    pub sessions: &'a [Session],
    pub limits: Limits,
    pub paused: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_parallel_agents: usize,
    pub max_active_rows: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assignment {
    pub task: TaskId,
    pub agent: AgentId,
    pub model: String,
    pub session: SessionPlan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionPlan {
    Fresh,
    Resume(SessionId),
}
