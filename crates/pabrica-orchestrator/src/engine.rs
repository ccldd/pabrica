//! The engine loop: one task owns all state and answers `Command`s in order. Owned by stream S8.

use std::sync::Arc;

use pabrica_agents::AgentDriver;
use pabrica_config::ConfigApi;
use pabrica_integrations::Provider;
use pabrica_store::StoreApi;

use crate::{Clock, Workspaces};

pub struct EngineDeps {
    pub store: Arc<dyn StoreApi>,
    pub config: Arc<dyn ConfigApi>,
    pub providers: Vec<Arc<dyn Provider>>,
    pub driver: Arc<dyn AgentDriver>,
    pub workspaces: Arc<dyn Workspaces>,
    pub clock: Arc<dyn Clock>,
}

/// `Engine::start(deps) -> EngineHandle` spawns the loop on the current tokio runtime.
pub struct Engine;
