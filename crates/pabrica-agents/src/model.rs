//! Picks the model per agent and task kind (`pabrica_core::default_model` plus config). Owned by stream S6.

use std::collections::BTreeMap;

use pabrica_core::{Agent, AgentId, AgentRole, ModelPolicy, TaskKind, default_model};
use serde::{Deserialize, Serialize};

/// Overrides for the dynamic model table. Values are CLI model aliases or full names.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ModelTable(pub BTreeMap<TaskKind, String>);

impl ModelTable {
    /// The override for `kind`, else the built-in default.
    pub fn model_for(&self, kind: TaskKind) -> &str {
        self.0
            .get(&kind)
            .map(String::as_str)
            .unwrap_or_else(|| default_model(kind))
    }
}

/// The model a session for `agent` on a `kind` task runs with.
pub fn pick_model(agent: &Agent, kind: TaskKind, table: &ModelTable) -> String {
    match &agent.model {
        ModelPolicy::Fixed(m) => m.clone(),
        ModelPolicy::Dynamic => table.model_for(kind).to_owned(),
    }
}

/// Architect, Developer, Reviewer, Tester and me. Used when config has no roster.
pub fn default_roster() -> Vec<Agent> {
    let agent = |id: &str, name: &str, role, model: &str| Agent {
        id: AgentId::from(id),
        name: name.into(),
        role,
        model: ModelPolicy::Fixed(model.into()),
        enabled: true,
    };
    vec![
        agent("architect", "Architect", AgentRole::Architect, "fable"),
        agent("developer", "Developer", AgentRole::Developer, "opus"),
        agent("reviewer", "Reviewer", AgentRole::Reviewer, "fable"),
        agent("tester", "Tester", AgentRole::Tester, "opus"),
        Agent {
            id: AgentId::me(),
            name: "me".into(),
            role: AgentRole::Human,
            model: ModelPolicy::Dynamic,
            enabled: true,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dynamic() -> Agent {
        Agent {
            id: AgentId::from("dyn"),
            name: "Dyn".into(),
            role: AgentRole::Dynamic,
            model: ModelPolicy::Dynamic,
            enabled: true,
        }
    }

    #[test]
    fn fixed_agents_keep_their_model() {
        let roster = default_roster();
        let t = ModelTable::default();
        assert_eq!(pick_model(&roster[0], TaskKind::Develop, &t), "fable");
        assert_eq!(pick_model(&roster[1], TaskKind::Research, &t), "opus");
        assert_eq!(pick_model(&roster[2], TaskKind::Review, &t), "fable");
        assert_eq!(pick_model(&roster[3], TaskKind::Test, &t), "opus");
        assert!(roster[4].is_human());
    }

    #[test]
    fn dynamic_agents_use_the_table() {
        let t = ModelTable::default();
        for k in [
            TaskKind::Research,
            TaskKind::Plan,
            TaskKind::Split,
            TaskKind::Review,
            TaskKind::CodeReview,
            TaskKind::Investigate,
        ] {
            assert_eq!(pick_model(&dynamic(), k, &t), "fable");
        }
        for k in [
            TaskKind::Develop,
            TaskKind::Fix,
            TaskKind::Test,
            TaskKind::FixCi,
            TaskKind::CleanupMerged,
            TaskKind::PrSummary,
        ] {
            assert_eq!(pick_model(&dynamic(), k, &t), "opus");
        }
    }

    #[test]
    fn config_overrides_the_table() {
        let t: ModelTable = serde_json::from_str(r#"{"develop":"fable"}"#).unwrap();
        assert_eq!(pick_model(&dynamic(), TaskKind::Develop, &t), "fable");
        assert_eq!(pick_model(&dynamic(), TaskKind::Fix, &t), "opus");
    }
}
