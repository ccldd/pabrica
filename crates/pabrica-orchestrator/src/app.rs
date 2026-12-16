//! Builds the real engine for the desktop app: config, store, providers, driver, then the loop.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use pabrica_agents::{AgentDriver, ClaudeDriver};
use pabrica_config::{
    ConfigApi, ConfigStore, Paths, SecretStore, ThemeStore, secret_key_for, system_secret_store,
};
use pabrica_core::EngineHandle;
use pabrica_integrations::Provider;
use pabrica_integrations::ado::{AdoConfig, AdoProvider};
use pabrica_integrations::github::{GithubConfig, GithubProvider};
use pabrica_integrations::gitlab::{GitlabConfig, GitlabProvider};
use pabrica_store::Store;

use crate::*;

/// The engine and the runtime it runs on; drop it to stop both.
pub struct App {
    pub handle: EngineHandle,
    _runtime: tokio::runtime::Runtime,
}

/// The real engine with the folders from the environment, for `main`.
pub fn start_from_system() -> anyhow::Result<App> {
    start(&Paths::from_system())
}

/// Opens everything under `paths` and starts the engine on its own worker threads.
pub fn start(paths: &Paths) -> anyhow::Result<App> {
    std::fs::create_dir_all(&paths.data_dir).context("creating the data folder")?;
    let config = ConfigStore::open(paths.config_file()).context("reading the config")?;
    // A broken watcher only costs live reload.
    if let Err(e) = config.watch_file() {
        tracing::warn!("config reload is off: {e}");
    }
    let themes = ThemeStore::open(paths.themes_dir()).context("opening the themes folder")?;
    if let Err(e) = themes.watch_dir() {
        tracing::warn!("theme reload is off: {e}");
    }
    let store = Store::open(&paths.data_dir.join("pabrica.db")).context("opening the database")?;
    let secrets: Arc<dyn SecretStore> = Arc::new(system_secret_store());
    let cfg = config.current();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);

    let mut providers: Vec<Arc<dyn Provider>> = Vec::new();
    for acct in &cfg.integrations.github {
        let id = acct.id.clone().into();
        let token = match secrets.get(&secret_key_for(&id)) {
            Ok(Some(t)) => t,
            // No token yet: the integration shows as unconfigured until one is set.
            _ => continue,
        };
        let mut gc = GithubConfig::new(id, &acct.host);
        gc.track_review_requests = acct.auto_track_review_requests;
        gc.claude_bot = acct.claude_bot.clone();
        if let Ok(re) = regex::Regex::new(&acct.test_check_pattern) {
            gc.test_check_pattern = re;
        }
        let snapshots = Arc::new(StoreSnapshots(store.clone()));
        match GithubProvider::connect(gc, &token, Arc::new(store.clone()), snapshots) {
            Ok(p) => providers.push(Arc::new(p)),
            Err(e) => tracing::warn!("GitHub {} is off: {e}", acct.id),
        }
    }

    for acct in &cfg.integrations.gitlab {
        let id = acct.id.clone().into();
        let Ok(Some(token)) = secrets.get(&secret_key_for(&id)) else {
            continue;
        };
        let mut gc = GitlabConfig::new(id, &acct.base_url);
        gc.tls_ca_file = acct.tls_ca_file.clone();
        gc.claude_bot = acct.claude_bot.clone();
        let snapshots = Arc::new(StoreSnapshots(store.clone()));
        match GitlabProvider::connect(gc, &token, Arc::new(store.clone()), snapshots) {
            Ok(p) => providers.push(Arc::new(p)),
            Err(e) => tracing::warn!("GitLab {} is off: {e}", acct.id),
        }
    }
    for acct in &cfg.integrations.ado {
        let id = acct.id.clone().into();
        let Ok(Some(token)) = secrets.get(&secret_key_for(&id)) else {
            continue;
        };
        let seen = Arc::new(StoreWorkItems(store.clone()));
        let ac = AdoConfig::from_account(acct);
        match AdoProvider::connect(ac, &token, Arc::new(store.clone()), seen) {
            Ok(p) => providers.push(Arc::new(p)),
            Err(e) => tracing::warn!("Azure DevOps {} is off: {e}", acct.id),
        }
    }

    let driver: Arc<dyn AgentDriver> = match ClaudeDriver::locate(cfg.agents.claude_path.clone()) {
        Ok(d) => Arc::new(d),
        // Without `claude` the board still works; agent tasks fail with a clear reason.
        Err(e) => {
            tracing::warn!("claude not found: {e}");
            Arc::new(MissingDriver(e.to_string()))
        }
    };
    let autostart: Arc<dyn Autostart> = match OsAutostart::for_current_exe() {
        Ok(a) => Arc::new(a),
        Err(e) => {
            tracing::warn!("launch at login is unavailable: {e}");
            Arc::new(MemoryAutostart::default())
        }
    };

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("pabrica-engine")
        .build()
        .context("starting the engine runtime")?;
    let deps = EngineDeps {
        store: Arc::new(SqliteEngineStore::new(store, clock.clone())),
        config: Arc::new(config),
        providers,
        driver,
        workspaces: Arc::new(GitWorkspaces::new(&paths.data_dir)),
        clock,
        notifier: Arc::new(DesktopNotifier),
        autostart,
        secrets: Some(secrets),
        themes: Some(Arc::new(themes)),
        ptys: Arc::new(OsPtys),
        connector: Arc::new(HttpConnector),
        options: EngineOptions {
            tick: Duration::from_secs(5),
            poll_every: Some(Duration::from_secs(60)),
            data_dir: paths.data_dir.clone(),
        },
    };
    let handle = runtime.block_on(async { Engine::start(deps) });
    Ok(App {
        handle,
        _runtime: runtime,
    })
}

/// Stands in when `claude` is not installed, so every start fails with the reason.
struct MissingDriver(String);

#[async_trait::async_trait]
impl AgentDriver for MissingDriver {
    async fn start(
        &self,
        _spec: pabrica_agents::SessionSpec,
    ) -> Result<pabrica_agents::SessionHandle, pabrica_agents::AgentError> {
        Err(pabrica_agents::AgentError::NotFound(self.0.clone()))
    }
}
