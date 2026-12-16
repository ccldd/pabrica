//! The config file's types and the live config interface. Owned by stream S2.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use pabrica_core::{AgentRole, ConfigProblem, ModelPolicy, PipelineTemplates, RepoId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub app: AppConfig,
    pub orchestrator: OrchestratorConfig,
    pub agents: AgentsConfig,
    pub repos: Vec<RepoConfig>,
    pub integrations: IntegrationsConfig,
    pub pipelines: PipelineTemplates,
    /// Action name to keystroke.
    pub keymap: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub launch_at_login: bool,
    pub start_minimised: bool,
    /// A theme name; S2 extends this to the `{ light, dark }` form.
    pub theme: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OrchestratorConfig {
    pub auto_start: bool,
    pub max_parallel_agents: u32,
    pub max_active_rows: u32,
}

impl Default for OrchestratorConfig {
    fn default() -> Self {
        Self {
            auto_start: true,
            max_parallel_agents: 3,
            max_active_rows: 2,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentsConfig {
    pub roster: Vec<RosterEntry>,
    pub context: ContextConfig,
    pub permission_mode: Option<String>,
    pub chat_model: Option<String>,
    pub claude_path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RosterEntry {
    pub name: String,
    pub role: AgentRole,
    pub model: ModelPolicy,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextConfig {
    pub compact_at: f32,
    pub fresh_at: f32,
}

impl Default for ContextConfig {
    fn default() -> Self {
        Self {
            compact_at: 0.60,
            fresh_at: 0.85,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RepoConfig {
    pub id: RepoId,
    pub path: PathBuf,
    #[serde(default)]
    pub default_branch: Option<String>,
    #[serde(default)]
    pub isolation: Isolation,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Isolation {
    #[default]
    Worktree,
    Clone,
    InPlace,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IntegrationsConfig {
    pub github: Vec<GithubAccount>,
    pub ado: Vec<AdoAccount>,
    pub gitlab: Vec<GitlabAccount>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GithubAccount {
    pub id: String,
    pub host: String,
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub auto_track_review_requests: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdoAccount {
    pub id: String,
    pub base_url: String,
    pub project: String,
    #[serde(default)]
    pub api_version: Option<String>,
    #[serde(default)]
    pub tls_ca_file: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GitlabAccount {
    pub id: String,
    pub base_url: String,
    #[serde(default)]
    pub tls_ca_file: Option<PathBuf>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config is invalid: {0:?}")]
    Invalid(Vec<ConfigProblem>),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

/// A file edit or a patch was applied.
#[derive(Clone, Debug)]
pub struct ConfigChange {
    pub config: Arc<Config>,
}

#[async_trait]
pub trait ConfigApi: Send + Sync {
    fn current(&self) -> Arc<Config>;
    /// Applies a JSON merge patch, validates, writes the file atomically.
    async fn patch(&self, patch: serde_json::Value) -> Result<Arc<Config>, ConfigError>;
    /// File edits and patches.
    fn watch(&self) -> flume::Receiver<ConfigChange>;
    fn problems(&self) -> Vec<ConfigProblem>;
}
