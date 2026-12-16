//! Domain types for pabrica. No IO lives here.
//!
//! This is the M0 slice model. `docs/specs/data-model.md` is the source of truth;
//! the data-model stream replaces these types to match it.

pub mod sample;

use serde::{Deserialize, Serialize};

/// The phase a task sits in. These are the board's columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Proposed,
    Research,
    Plan,
    Development,
    Review,
    HumanReview,
    Test,
    Complete,
}

impl Phase {
    pub const ALL: [Phase; 8] = [
        Phase::Proposed,
        Phase::Research,
        Phase::Plan,
        Phase::Development,
        Phase::Review,
        Phase::HumanReview,
        Phase::Test,
        Phase::Complete,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Phase::Proposed => "Proposed",
            Phase::Research => "Research",
            Phase::Plan => "Plan",
            Phase::Development => "Development",
            Phase::Review => "Review",
            Phase::HumanReview => "Human review",
            Phase::Test => "Test",
            Phase::Complete => "Complete",
        }
    }
}

/// Where a task stands inside its phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Queued,
    InProgress,
    /// Waiting on the human. Shown red.
    Blocked,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowKind {
    Feature,
    Bug,
    PrReview,
    WorkItem,
    Personal,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub role: String,
    pub model: Option<String>,
    pub human: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub phase: Phase,
    pub status: TaskStatus,
    pub assignee: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Row {
    pub id: String,
    pub title: String,
    pub kind: RowKind,
    pub priority: u32,
    pub pr_url: Option<String>,
    pub work_item_url: Option<String>,
    pub tasks: Vec<Task>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Board {
    pub rows: Vec<Row>,
    pub agents: Vec<Agent>,
}

impl Board {
    pub fn tasks_in<'a>(&'a self, row: &'a Row, phase: Phase) -> impl Iterator<Item = &'a Task> {
        row.tasks.iter().filter(move |t| t.phase == phase)
    }

    pub fn agent(&self, id: &str) -> Option<&Agent> {
        self.agents.iter().find(|a| a.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_board_has_a_task_in_each_used_phase() {
        let board = sample::board();
        let row = &board.rows[0];
        assert!(board.tasks_in(row, Phase::Development).count() >= 1);
        assert!(board.agent("me").is_some_and(|a| a.human));
    }
}
