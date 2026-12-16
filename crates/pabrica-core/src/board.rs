//! Board snapshots and filters. Filtering runs in the engine so the API sees the same board.

use serde::{Deserialize, Serialize};

use crate::ids::*;
use crate::integration::{PrSnapshot, WorkItemSnapshot};
use crate::model::*;
use crate::rules::derive_phase;
use crate::todo::Todo;

/// Toolbar filter chips. They combine with AND.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BoardFilter {
    pub assigned_to_me: bool,
    pub blocked: bool,
    /// Rows with a Claude mention that Claude answered.
    pub answered: bool,
    pub has_pr: bool,
    pub draft_pr: bool,
    pub has_session: bool,
    pub reviewing: bool,
    pub kinds: Vec<RowKind>,
    pub text: Option<String>,
    pub include_closed: bool,
}

impl BoardFilter {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn matches(&self, v: &RowView) -> bool {
        let open_tasks = || v.tasks.iter().filter(|t| t.task.is_open());
        (self.include_closed || v.row.is_open())
            && (!self.assigned_to_me || open_tasks().any(|t| t.task.is_assigned_to_me()))
            && (!self.blocked || open_tasks().any(|t| t.task.status == TaskStatus::Blocked))
            && (!self.answered || open_tasks().any(|t| t.task.status == TaskStatus::Answered))
            && (!self.has_pr || v.row.pr.is_some())
            && (!self.draft_pr || v.pr.as_ref().is_some_and(|p| p.draft))
            && (!self.has_session
                || v.tasks
                    .iter()
                    .any(|t| t.session.as_ref().is_some_and(|s| s.state.is_live())))
            && (!self.reviewing || v.row.kind == RowKind::PrReview)
            && (self.kinds.is_empty() || self.kinds.contains(&v.row.kind))
            && self.text.as_deref().is_none_or(|q| {
                let q = q.trim().to_lowercase();
                q.is_empty()
                    || v.row.title.to_lowercase().contains(&q)
                    || v.tasks
                        .iter()
                        .any(|t| t.task.title.to_lowercase().contains(&q))
            })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BoardSnapshot {
    pub rows: Vec<RowView>,
    pub counts: BoardCounts,
}

/// Task counts over the rows in the snapshot. Blocked always means blocked on me.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardCounts {
    pub rows: u32,
    pub waiting: u32,
    pub in_progress: u32,
    pub blocked: u32,
    pub closed: u32,
    #[serde(default)]
    pub answered: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RowView {
    pub row: Row,
    pub phase: Phase,
    /// Ordered by `Task::order`.
    pub tasks: Vec<TaskView>,
    #[serde(default)]
    pub pr: Option<PrSnapshot>,
    #[serde(default)]
    pub work_item: Option<WorkItemSnapshot>,
    /// Assignees of open tasks, for the avatars.
    pub agents: Vec<AgentId>,
}

impl RowView {
    pub fn tasks_in(&self, status: TaskStatus) -> impl Iterator<Item = &TaskView> {
        self.tasks.iter().filter(move |t| t.task.status == status)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskView {
    pub task: Task,
    #[serde(default)]
    pub assignee_name: Option<String>,
    #[serde(default)]
    pub session: Option<SessionSummary>,
}

/// What a card shows about a running session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: SessionId,
    pub state: SessionState,
    pub context_tokens: u64,
    pub context_limit: u64,
    #[serde(default)]
    pub last_action: Option<String>,
}

impl From<&Session> for SessionSummary {
    fn from(s: &Session) -> Self {
        Self {
            id: s.id.clone(),
            state: s.state,
            context_tokens: s.context_tokens,
            context_limit: s.context_limit,
            last_action: s.last_action.clone(),
        }
    }
}

/// `row.get`: the row detail pane.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RowDetail {
    pub view: RowView,
    pub artifacts: Vec<Artifact>,
    pub decisions: Vec<Decision>,
    /// Todos that link to this row.
    pub todos: Vec<Todo>,
    /// Rows split from this one.
    pub children: Vec<RowId>,
    /// Every status change of the row's tasks, oldest first.
    #[serde(default)]
    pub history: Vec<TaskStatusChange>,
}

/// One task status change, kept for the row Timeline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskStatusChange {
    pub task_id: TaskId,
    pub row_id: RowId,
    pub from: TaskStatus,
    pub to: TaskStatus,
    pub at: Timestamp,
    /// Who moved it: an agent id, `me`, `pabrica`, or the author of a Claude answer.
    pub by: String,
}

/// `task.get`: the task detail pane.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskDetail {
    pub view: TaskView,
    pub row: Row,
    #[serde(default)]
    pub session: Option<Session>,
    pub artifacts: Vec<Artifact>,
}

/// Everything needed to draw one row.
pub struct BoardSource<'a> {
    pub rows: &'a [Row],
    pub tasks: &'a [Task],
    pub agents: &'a [Agent],
    pub sessions: &'a [Session],
    pub prs: &'a [PrSnapshot],
    pub work_items: &'a [WorkItemSnapshot],
}

impl BoardSource<'_> {
    pub fn row_view(&self, row: &Row) -> RowView {
        let mut tasks: Vec<&Task> = self.tasks.iter().filter(|t| t.row_id == row.id).collect();
        tasks.sort_by_key(|t| (t.order, t.created_at));
        let owned: Vec<Task> = tasks.iter().map(|t| (*t).clone()).collect();
        let phase = derive_phase(row, &owned);
        let mut agents: Vec<AgentId> = Vec::new();
        for t in tasks.iter().filter(|t| t.is_open()) {
            if let Some(a) = &t.assignee
                && !agents.contains(a)
            {
                agents.push(a.clone());
            }
        }
        RowView {
            row: row.clone(),
            phase,
            tasks: owned.into_iter().map(|t| self.task_view(t)).collect(),
            pr: row
                .pr
                .as_ref()
                .and_then(|r| self.prs.iter().find(|p| &p.pr == r).cloned()),
            work_item: row
                .work_item
                .as_ref()
                .and_then(|r| self.work_items.iter().find(|w| &w.wi == r).cloned()),
            agents,
        }
    }

    pub fn task_view(&self, task: Task) -> TaskView {
        let assignee_name = task
            .assignee
            .as_ref()
            .and_then(|id| self.agents.iter().find(|a| &a.id == id))
            .map(|a| a.name.clone());
        let session = task
            .session
            .as_ref()
            .and_then(|id| self.sessions.iter().find(|s| &s.id == id))
            .map(SessionSummary::from);
        TaskView {
            task,
            assignee_name,
            session,
        }
    }

    /// Rows in rank order, filtered, with counts over what is shown.
    pub fn snapshot(&self, filter: &BoardFilter) -> BoardSnapshot {
        let mut rows: Vec<&Row> = self.rows.iter().collect();
        rows.sort_by_key(|r| (r.rank, r.created_at));
        let rows: Vec<RowView> = rows
            .into_iter()
            .map(|r| self.row_view(r))
            .filter(|v| filter.matches(v))
            .collect();
        let mut counts = BoardCounts {
            rows: rows.len() as u32,
            ..Default::default()
        };
        for t in rows.iter().flat_map(|r| &r.tasks) {
            match t.task.status {
                TaskStatus::Waiting => counts.waiting += 1,
                TaskStatus::InProgress => counts.in_progress += 1,
                TaskStatus::Blocked => counts.blocked += 1,
                TaskStatus::Closed => counts.closed += 1,
                TaskStatus::Answered => counts.answered += 1,
            }
        }
        BoardSnapshot { rows, counts }
    }
}
