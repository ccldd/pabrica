//! When to compact or start fresh. Owned by stream S6.

use pabrica_core::TaskId;

use crate::driver::AgentEvent;

/// The message that makes Claude Code compact its context.
pub const COMPACT_COMMAND: &str = "/compact";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContextPolicy {
    pub compact_at: f32,
    pub fresh_at: f32,
}

impl Default for ContextPolicy {
    fn default() -> Self {
        Self {
            compact_at: 0.60,
            fresh_at: 0.85,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextAction {
    None,
    /// Send `COMPACT_COMMAND` as the next user turn.
    Compact,
    /// Send `handoff_request`, end the session, start a fresh one with the handoff.
    FreshWithHandoff,
}

/// `usage` is the context ratio, 0.0 to 1.0. Both actions wait for a turn boundary.
pub fn decide(usage: f32, at_turn_boundary: bool, policy: &ContextPolicy) -> ContextAction {
    if !at_turn_boundary {
        ContextAction::None
    } else if usage >= policy.fresh_at {
        ContextAction::FreshWithHandoff
    } else if usage >= policy.compact_at {
        ContextAction::Compact
    } else {
        ContextAction::None
    }
}

/// Tracks one session's context from its events and says what to do when a turn ends.
#[derive(Clone, Debug, Default)]
pub struct ContextMonitor {
    pub policy: ContextPolicy,
    pub context_tokens: u64,
    pub context_limit: u64,
}

impl ContextMonitor {
    pub fn new(policy: ContextPolicy) -> Self {
        Self {
            policy,
            ..Self::default()
        }
    }

    pub fn ratio(&self) -> f32 {
        if self.context_limit == 0 {
            0.0
        } else {
            (self.context_tokens as f64 / self.context_limit as f64) as f32
        }
    }

    /// Returns an action only on `TurnEnded`; usage events just update the numbers.
    pub fn observe(&mut self, ev: &AgentEvent) -> ContextAction {
        match ev {
            AgentEvent::Usage {
                context_tokens,
                context_limit,
                ..
            } => {
                self.context_tokens = *context_tokens;
                self.context_limit = *context_limit;
                ContextAction::None
            }
            AgentEvent::TurnEnded { .. } => decide(self.ratio(), true, &self.policy),
            _ => ContextAction::None,
        }
    }
}

/// The user turn that asks an agent to write its handoff before a fresh session.
pub fn handoff_request(task: &TaskId) -> String {
    format!(
        "Your context window is nearly full, so this session will end and a fresh one will \
         continue task {task}. Write a handoff now: what is done, what is left, open questions, \
         and the files that matter. Save it with \
         `pabrica api artifact.add '{{\"task_id\":\"{task}\",\"kind\":\"summary\",\
         \"title\":\"Handoff\",\"content_md\":\"...\"}}'`, then stop. Do not call task.complete."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decide_at_each_threshold() {
        let p = ContextPolicy::default();
        assert_eq!(decide(0.0, true, &p), ContextAction::None);
        assert_eq!(decide(0.599, true, &p), ContextAction::None);
        assert_eq!(decide(0.60, true, &p), ContextAction::Compact);
        assert_eq!(decide(0.849, true, &p), ContextAction::Compact);
        assert_eq!(decide(0.85, true, &p), ContextAction::FreshWithHandoff);
        assert_eq!(decide(1.2, true, &p), ContextAction::FreshWithHandoff);
    }

    #[test]
    fn nothing_happens_mid_turn() {
        let p = ContextPolicy::default();
        assert_eq!(decide(0.7, false, &p), ContextAction::None);
        assert_eq!(decide(0.95, false, &p), ContextAction::None);
    }

    #[test]
    fn monitor_acts_at_turn_end() {
        let mut m = ContextMonitor::new(ContextPolicy::default());
        let usage = AgentEvent::Usage {
            context_tokens: 700,
            context_limit: 1000,
            cost_usd: 0.0,
        };
        assert_eq!(m.observe(&usage), ContextAction::None);
        let end = AgentEvent::TurnEnded {
            is_error: false,
            last_text: String::new(),
        };
        assert_eq!(m.observe(&end), ContextAction::Compact);
    }

    #[test]
    fn handoff_names_the_task() {
        let t = TaskId::from("task_7");
        let s = handoff_request(&t);
        assert!(s.contains("\"task_id\":\"task_7\"") && s.contains("artifact.add"));
    }
}
