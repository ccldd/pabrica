//! Spawns `claude` in stream-json mode and drives one session. Owned by stream S6.

use std::path::PathBuf;

use async_trait::async_trait;
use pabrica_core::SessionId;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionMode {
    #[default]
    Default,
    AcceptEdits,
    Plan,
    BypassPermissions,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionSpec {
    pub session: SessionId,
    /// A stored Claude session id to `--resume`.
    pub resume: Option<String>,
    pub cwd: PathBuf,
    pub model: String,
    pub prompt: String,
    pub system_append: String,
    pub permission_mode: PermissionMode,
    pub env: Vec<(String, String)>,
}

pub struct SessionHandle {
    pub events: flume::Receiver<AgentEvent>,
    /// Send a user turn, answer a permission request, interrupt, or stop.
    pub control: flume::Sender<AgentControl>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AgentEvent {
    Started {
        claude_session_id: String,
    },
    AssistantText(String),
    ToolUse {
        name: String,
        summary: String,
    },
    PermissionRequest {
        request_id: String,
        tool: String,
        input: serde_json::Value,
    },
    Usage {
        context_tokens: u64,
        context_limit: u64,
        cost_usd: f64,
    },
    TurnEnded {
        is_error: bool,
        last_text: String,
    },
    Exited {
        code: Option<i32>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum AgentControl {
    UserMessage(String),
    PermissionReply {
        request_id: String,
        allow: bool,
        note: Option<String>,
    },
    Interrupt,
    Stop,
}

#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("claude was not found: {0}")]
    NotFound(String),
    #[error("could not start claude: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

#[async_trait]
pub trait AgentDriver: Send + Sync {
    async fn start(&self, spec: SessionSpec) -> Result<SessionHandle, AgentError>;
}
