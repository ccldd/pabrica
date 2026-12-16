//! Global search: the command palette's local index hits.

use serde::{Deserialize, Serialize};

use crate::refs::EntityRef;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchKind {
    Row,
    Task,
    Todo,
    Agent,
    Session,
    Pr,
    WorkItem,
    Artifact,
    Decision,
    Command,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SearchQuery {
    pub text: String,
    /// Empty means every kind.
    #[serde(default)]
    pub kinds: Vec<SearchKind>,
    #[serde(default = "default_limit")]
    pub limit: u32,
}

fn default_limit() -> u32 {
    50
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    pub target: EntityRef,
    pub kind: SearchKind,
    pub title: String,
    #[serde(default)]
    pub snippet: String,
    pub score: f32,
}
