//! When to compact or start fresh. Owned by stream S6.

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
    Compact,
    FreshWithHandoff,
}
