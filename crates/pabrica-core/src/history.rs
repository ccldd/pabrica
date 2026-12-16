//! Things you opened: the History page and the sidebar's Recent list.

use serde::{Deserialize, Serialize};

use crate::ids::*;
use crate::integration::RemoteState;
use crate::refs::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: HistoryId,
    pub target: EntityRef,
    /// Stored, so the entry still reads well if the target is deleted.
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    pub visited_at: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecentItem {
    pub target: EntityRef,
    pub title: String,
    /// PR or work item state, for the dot.
    #[serde(default)]
    pub state: Option<RemoteState>,
    pub last_visited: Timestamp,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryFilter {
    #[serde(default)]
    pub kinds: Vec<EntityKind>,
    #[serde(default)]
    pub text: Option<String>,
    /// Page backwards: only entries visited before this.
    #[serde(default)]
    pub before: Option<Timestamp>,
    #[serde(default = "default_limit")]
    pub limit: u32,
}

fn default_limit() -> u32 {
    100
}

impl Default for HistoryFilter {
    fn default() -> Self {
        Self {
            kinds: Vec::new(),
            text: None,
            before: None,
            limit: default_limit(),
        }
    }
}

impl HistoryFilter {
    pub fn matches(&self, e: &HistoryEntry) -> bool {
        (self.kinds.is_empty() || self.kinds.contains(&e.target.kind()))
            && self.before.is_none_or(|b| e.visited_at < b)
            && self.text.as_deref().is_none_or(|t| {
                let t = t.to_lowercase();
                e.title.to_lowercase().contains(&t)
                    || e.subtitle
                        .as_deref()
                        .is_some_and(|s| s.to_lowercase().contains(&t))
            })
    }
}

/// Repeat visits within this many seconds update the last entry instead of adding one.
pub const REVISIT_WINDOW_SECS: i64 = 60;
