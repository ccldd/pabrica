//! The engine loop: one task owns all state and answers `Command`s in order. Owned by stream S8.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use pabrica_agents::{
    AgentControl, AgentDriver, AgentEvent, PermissionMode, SessionHandle, SessionSpec,
};
use pabrica_config::{ConfigApi, SecretStore, ThemeApi, secret_key_for};
use pabrica_core::*;
use pabrica_integrations::{Provider, ProviderAction, ProviderError, Tracked};
use tokio::sync::watch;

use crate::chat::{ChatLaunch, Chats};
use crate::persist::EngineStore;
use crate::state::{Effect, Launch, State};
use crate::{Autostart, Clock, OsNotifier, Ptys, Workspace, Workspaces};
use pabrica_agents::{PtyInput, PtySpec};

pub struct EngineDeps {
    pub store: Arc<dyn EngineStore>,
    pub config: Arc<dyn ConfigApi>,
    /// Fixed providers, never rebuilt.
    pub providers: Vec<Arc<dyn Provider>>,
    /// Builds a provider per configured account that has a token, and rebuilds it when the
    /// account or token changes.
    pub accounts: Option<Arc<dyn crate::ProviderFactory>>,
    pub driver: Arc<dyn AgentDriver>,
    pub workspaces: Arc<dyn Workspaces>,
    pub clock: Arc<dyn Clock>,
    pub notifier: Arc<dyn OsNotifier>,
    pub autostart: Arc<dyn Autostart>,
    pub secrets: Option<Arc<dyn SecretStore>>,
    pub themes: Option<Arc<dyn ThemeApi>>,
    pub ptys: Arc<dyn Ptys>,
    /// Builds throwaway providers for `integration.test`.
    pub connector: Arc<dyn crate::Connector>,
    pub options: EngineOptions,
}

#[derive(Clone, Debug)]
pub struct EngineOptions {
    /// How often the scheduler and reminders run without any other event.
    pub tick: Duration,
    /// How often each provider is polled; `None` turns the built-in poller off.
    pub poll_every: Option<Duration>,
    /// Attachments go under `<data_dir>/attachments`.
    pub data_dir: PathBuf,
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(5),
            poll_every: Some(Duration::from_secs(60)),
            data_dir: PathBuf::from("."),
        }
    }
}

/// A started engine: the handle, plus a way to feed it events from an outside poller.
pub struct Running {
    pub handle: EngineHandle,
    pub integration_events: flume::Sender<Vec<IntegrationEvent>>,
}

pub struct Engine;

impl Engine {
    /// Spawns the loop on the current tokio runtime and returns the handle.
    pub fn start(deps: EngineDeps) -> EngineHandle {
        Self::spawn(deps).handle
    }

    pub fn spawn(deps: EngineDeps) -> Running {
        let (handle, inbox) = EngineHandle::channel();
        let (ext_tx, ext_rx) = flume::unbounded();
        tokio::spawn(run(deps, inbox, ext_rx));
        Running {
            handle,
            integration_events: ext_tx,
        }
    }
}

/// What spawned work reports back to the loop.
enum Internal {
    Launched {
        session: SessionId,
        workspace: Workspace,
        handle: SessionHandle,
    },
    LaunchFailed {
        session: SessionId,
        error: String,
    },
    Agent {
        session: SessionId,
        event: AgentEvent,
    },
    Gone {
        session: SessionId,
    },
    Integration(Vec<IntegrationEvent>),
    Polled(IntegrationHealth),
    Identity(Identity),
    PrDetail(Box<PrDetail>),
    WorkItemDetail(Box<WorkItemDetail>),
    TerminalGone(TerminalId),
    /// Clears the "already asked" mark so a retry can try again.
    MarkReadyFailed {
        pr: PrRef,
        error: String,
        /// Raise a notification: nobody is waiting on a reply.
        notify: bool,
    },
    ChatLaunched {
        chat: ChatId,
        epoch: u64,
        handle: SessionHandle,
    },
    ChatLaunchFailed {
        chat: ChatId,
        epoch: u64,
        error: String,
    },
    ChatEvent {
        chat: ChatId,
        epoch: u64,
        event: AgentEvent,
    },
    ChatGone {
        chat: ChatId,
        epoch: u64,
    },
}

/// An open PTY. `ready` fires on the first resize, once the view listens.
struct Term {
    input: flume::Sender<PtyInput>,
    ready: Option<tokio::sync::oneshot::Sender<()>>,
    session: Option<SessionId>,
}

type ReplyTx = flume::Sender<Result<Reply, EngineError>>;

struct Core {
    deps: Arc<EngineDeps>,
    state: State,
    bus: EventBus,
    tx: flume::Sender<Internal>,
    controls: HashMap<SessionId, flume::Sender<AgentControl>>,
    tracked: watch::Sender<Tracked>,
    /// Merges waiting for the human to confirm.
    confirms: HashMap<String, (PrRef, MergeMethod, ReplyTx)>,
    last_orch: Option<OrchestratorState>,
    setup_lock: Arc<tokio::sync::Mutex<()>>,
    terminals: HashMap<TerminalId, Term>,
    next_terminal: u64,
    chats: Chats,
    /// The live chat processes, by epoch.
    chat_controls: HashMap<ChatId, (u64, flume::Sender<AgentControl>)>,
    providers: HashMap<ProviderId, LiveProvider>,
}

struct LiveProvider {
    provider: Arc<dyn Provider>,
    /// The account and token hash it was built from; `None` for a fixed provider.
    built_from: Option<(crate::Account, u64)>,
    poll: Option<tokio::task::AbortHandle>,
}

async fn run(deps: EngineDeps, inbox: EngineInbox, ext_rx: flume::Receiver<Vec<IntegrationEvent>>) {
    let deps = Arc::new(deps);
    let mut loaded = match deps.store.load().await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!("engine could not load its state: {e}");
            while let Ok(env) = inbox.requests.recv_async().await {
                let _ = env.reply.send(Err(EngineError::new(
                    ErrorCode::Internal,
                    format!("the engine could not load its state: {e}"),
                )));
            }
            return;
        }
    };
    let chats = Chats::new(std::mem::take(&mut loaded.chats));
    let now = deps.clock.now();
    let (tx, rx) = flume::unbounded();
    let (tracked, _) = watch::channel(Tracked::default());
    let mut core = Core {
        state: State::new(loaded, &deps.config.current(), now),
        deps: deps.clone(),
        bus: inbox.bus.clone(),
        tx,
        controls: HashMap::new(),
        tracked,
        confirms: HashMap::new(),
        last_orch: None,
        setup_lock: Arc::new(tokio::sync::Mutex::new(())),
        terminals: HashMap::new(),
        next_terminal: 0,
        chats,
        chat_controls: HashMap::new(),
        providers: HashMap::new(),
    };
    for l in core.state.recover(now) {
        core.launch(l);
    }
    for p in &deps.providers {
        core.add_provider(p.clone(), None);
    }
    core.reconcile_providers();
    core.after().await;

    let cfg_rx = deps.config.watch();
    let mut tick = tokio::time::interval(deps.options.tick);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let (mut ext_open, mut cfg_open) = (true, true);
    loop {
        tokio::select! {
            env = inbox.requests.recv_async() => match env {
                Ok(env) => core.command(env).await,
                Err(_) => break,
            },
            Ok(m) = rx.recv_async() => core.internal(m),
            evs = ext_rx.recv_async(), if ext_open => match evs {
                Ok(evs) => core.integration(evs),
                Err(_) => ext_open = false,
            },
            ch = cfg_rx.recv_async(), if cfg_open => match ch {
                Ok(ch) => {
                    core.state.apply_config(&ch.config);
                    core.state.out.events.push(Event::ConfigChanged);
                    core.reconcile_providers();
                }
                Err(_) => cfg_open = false,
            },
            _ = tick.tick() => {}
        }
        core.after().await;
    }
    // No orphaned shells or claude processes after the app quits.
    for t in core.terminals.values() {
        let _ = t.input.send(PtyInput::Kill);
    }
}

fn permission_mode(s: &str) -> PermissionMode {
    match s {
        "acceptEdits" => PermissionMode::AcceptEdits,
        "plan" => PermissionMode::Plan,
        "bypassPermissions" => PermissionMode::BypassPermissions,
        _ => PermissionMode::Default,
    }
}

fn remote(e: ProviderError) -> EngineError {
    EngineError::new(ErrorCode::Remote, e.to_string())
}

fn health_of(
    id: ProviderId,
    r: &Result<(), ProviderError>,
    p: &dyn Provider,
    now: Timestamp,
) -> IntegrationHealth {
    let (state, message) = match r {
        Ok(()) => (HealthState::Connected, None),
        Err(ProviderError::Auth) => (HealthState::AuthFailed, Some("sign-in failed".into())),
        Err(ProviderError::RateLimited) => (HealthState::RateLimited, None),
        Err(e) => (HealthState::Unreachable, Some(e.to_string())),
    };
    IntegrationHealth {
        id,
        state,
        identity: None,
        last_poll: Some(now),
        rate: Some(p.rate()),
        message,
    }
}

impl Core {
    fn now(&self) -> Timestamp {
        self.deps.clock.now()
    }

    fn provider(&self, id: &ProviderId) -> Option<Arc<dyn Provider>> {
        self.providers.get(id).map(|l| l.provider.clone())
    }

    /// Starts a provider (identity, then polling), replacing one with the same id.
    fn add_provider(&mut self, p: Arc<dyn Provider>, built_from: Option<(crate::Account, u64)>) {
        let id = p.id();
        self.remove_provider(&id);
        let poll = self.start_provider(p.clone());
        let live = LiveProvider {
            provider: p,
            built_from,
            poll,
        };
        self.providers.insert(id, live);
    }

    /// Stops a provider's poller and forgets its health.
    fn remove_provider(&mut self, id: &ProviderId) {
        if let Some(poll) = self.providers.remove(id).and_then(|l| l.poll) {
            poll.abort();
        }
        if self.state.health.remove(id).is_some() {
            self.state
                .out
                .events
                .push(Event::changed(Topic::Integrations, vec![]));
        }
    }

    /// Brings the account-built providers in line with the config and the saved tokens.
    /// Unchanged providers keep running; fixed ones are never touched.
    fn reconcile_providers(&mut self) {
        let Some(factory) = self.deps.accounts.clone() else {
            return;
        };
        let accounts = crate::accounts(&self.deps.config.current());
        let gone: Vec<ProviderId> = self
            .providers
            .iter()
            .filter(|(id, l)| l.built_from.is_some() && !accounts.iter().any(|a| &a.id() == *id))
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            self.remove_provider(&id);
        }
        for acct in accounts {
            let id = acct.id();
            let token = match self
                .deps
                .secrets
                .as_ref()
                .map(|s| s.get(&secret_key_for(&id)))
            {
                Some(Ok(Some(t))) => t,
                // A keystore hiccup keeps what runs; only a missing token stops it.
                Some(Err(e)) => {
                    tracing::warn!("could not read the token for {id}: {e}");
                    continue;
                }
                _ => {
                    if self
                        .providers
                        .get(&id)
                        .is_some_and(|l| l.built_from.is_some())
                    {
                        self.remove_provider(&id);
                    }
                    continue;
                }
            };
            let from = (acct, crate::providers::token_hash(&token));
            match self.providers.get(&id).map(|l| &l.built_from) {
                Some(None) => continue,
                Some(Some(have)) if have == &from => continue,
                _ => {}
            }
            match factory.build(&from.0, &token) {
                Ok(p) => self.add_provider(p, Some(from)),
                Err(e) => {
                    tracing::warn!("{id} is off: {e}");
                    self.remove_provider(&id);
                }
            }
        }
    }

    /// Fetches the identity, then polls on the built-in interval until aborted.
    fn start_provider(&self, p: Arc<dyn Provider>) -> Option<tokio::task::AbortHandle> {
        {
            let (p, tx) = (p.clone(), self.tx.clone());
            tokio::spawn(async move {
                if let Ok(me) = p.identity().await {
                    let _ = tx.send(Internal::Identity(me));
                }
            });
        }
        let every = self.deps.options.poll_every?;
        {
            let (tx, clock) = (self.tx.clone(), self.deps.clock.clone());
            let mut rx = self.tracked.subscribe();
            let task = tokio::spawn(async move {
                let mut iv = tokio::time::interval(every);
                loop {
                    iv.tick().await;
                    let id = p.id();
                    let all = rx.borrow_and_update().clone();
                    let t = Tracked {
                        hot_prs: all
                            .hot_prs
                            .into_iter()
                            .filter(|r| r.provider == id)
                            .collect(),
                        cold_prs: all
                            .cold_prs
                            .into_iter()
                            .filter(|r| r.provider == id)
                            .collect(),
                        work_items: all
                            .work_items
                            .into_iter()
                            .filter(|r| r.provider == id)
                            .collect(),
                        // Issue URLs name no account; each provider keeps its own host.
                        issues: all.issues,
                    };
                    let (r, evs) = match p.poll(&t).await {
                        Ok(evs) => (Ok(()), evs),
                        Err(e) => (Err(e), Vec::new()),
                    };
                    let h = health_of(id, &r, p.as_ref(), clock.now());
                    if tx.send(Internal::Polled(h)).is_err() {
                        break;
                    }
                    if !evs.is_empty() && tx.send(Internal::Integration(evs)).is_err() {
                        break;
                    }
                }
            });
            Some(task.abort_handle())
        }
    }

    fn integration(&mut self, evs: Vec<IntegrationEvent>) {
        let now = self.now();
        for e in evs {
            self.state.on_integration(e, now);
        }
    }

    fn internal(&mut self, m: Internal) {
        let now = self.now();
        match m {
            Internal::Launched {
                session,
                workspace,
                handle,
            } => self.launched(session, workspace, handle, now),
            Internal::LaunchFailed { session, error } => {
                self.state.session_failed(&session, error, now);
            }
            // The stopped headless process of a session the human took over.
            Internal::Agent { session, .. } | Internal::Gone { session }
                if self.state.is_interactive(&session) =>
            {
                self.controls.remove(&session);
            }
            Internal::Agent { session, event } => {
                if matches!(event, AgentEvent::Exited { .. }) {
                    self.controls.remove(&session);
                }
                self.state.on_agent_event(&session, event, now);
            }
            Internal::Gone { session } => {
                self.controls.remove(&session);
                self.state.session_gone(&session, None, now);
            }
            Internal::Integration(evs) => self.integration(evs),
            // A poll that finished as its provider was stopped is stale.
            Internal::Polled(h) if !self.providers.contains_key(&h.id) => {}
            Internal::Polled(mut h) => {
                h.identity = self
                    .state
                    .identities
                    .iter()
                    .find(|i| i.provider == h.id)
                    .map(|i| i.login.clone());
                self.state.on_polled(h, now);
            }
            Internal::Identity(me) => {
                self.state.identities.retain(|i| i.provider != me.provider);
                if let Some(h) = self.state.health.get_mut(&me.provider) {
                    h.identity = Some(me.login.clone());
                }
                self.state.identities.push(me);
            }
            Internal::PrDetail(d) => self.state.on_pr_detail(*d, now),
            Internal::WorkItemDetail(d) => self.state.on_work_item_detail(*d),
            Internal::MarkReadyFailed { pr, error, notify } => {
                self.state.mark_ready_failed(&pr, error, notify, now);
            }
            Internal::TerminalGone(id) => {
                if let Some(s) = self.terminals.remove(&id).and_then(|t| t.session) {
                    self.state.hand_back(&s, now);
                }
            }
            Internal::ChatLaunched {
                chat,
                epoch,
                handle,
            } => self.chat_launched(chat, epoch, handle),
            Internal::ChatLaunchFailed { chat, epoch, error } => {
                self.chats.launch_failed(&chat, epoch, error, now);
            }
            Internal::ChatEvent { chat, epoch, event } => {
                self.chats.on_event(&chat, epoch, event, now)
            }
            Internal::ChatGone { chat, epoch } => {
                if self
                    .chat_controls
                    .get(&chat)
                    .is_some_and(|(g, _)| *g == epoch)
                {
                    self.chat_controls.remove(&chat);
                }
                self.chats.gone(&chat, epoch, now);
            }
        }
    }

    fn launched(
        &mut self,
        session: SessionId,
        workspace: Workspace,
        handle: SessionHandle,
        now: Timestamp,
    ) {
        let wanted = self
            .state
            .session(&session)
            .is_some_and(|s| s.state == SessionState::Starting);
        if !wanted {
            // The task closed while the workspace was being prepared.
            let _ = handle.control.send(AgentControl::Stop);
            return;
        }
        self.state.live.insert(session.clone());
        self.controls.insert(session.clone(), handle.control);
        let task = self.state.session_mut(&session).and_then(|s| {
            s.cwd = workspace.path.clone();
            s.updated_at = now;
            s.task_id.clone()
        });
        self.state.save_session(&session);
        let row = task.and_then(|t| self.state.task(&t).ok().map(|t| t.row_id.clone()));
        if let (Some(b), Some(r)) = (workspace.branch, row)
            && let Ok(i) = self.state.row_index(&r)
            && self.state.rows[i].branch.is_none()
        {
            self.state.rows[i].branch = Some(b);
            self.state.save_row(i);
        }
        let (tx, events) = (self.tx.clone(), handle.events);
        tokio::spawn(async move {
            while let Ok(event) = events.recv_async().await {
                let _ = tx.send(Internal::Agent {
                    session: session.clone(),
                    event,
                });
            }
            let _ = tx.send(Internal::Gone { session });
        });
    }

    /// Prepares the workspace and starts the session in the background.
    fn launch(&mut self, l: Launch) {
        let deps = self.deps.clone();
        let tx = self.tx.clone();
        let lock = self.setup_lock.clone();
        tokio::spawn(async move {
            let cfg = deps.config.current();
            let repo = l.row.repo.as_ref().and_then(|r| cfg.repo(r)).cloned();
            let ws = {
                // Two tasks of one row must not race to create its worktree.
                let _g = lock.lock().await;
                deps.workspaces.ensure(&l.row, repo.as_ref()).await
            };
            let fail = |error: String| Internal::LaunchFailed {
                session: l.session.id.clone(),
                error,
            };
            let workspace = match ws {
                Ok(w) => w,
                Err(e) => {
                    let _ = tx.send(fail(e.to_string()));
                    return;
                }
            };
            let spec = SessionSpec {
                session: l.session.id.clone(),
                resume: l.resume.clone(),
                cwd: workspace.path.clone(),
                model: l.session.model.clone(),
                prompt: l.prompt.clone(),
                system_append: pabrica_agents::system_rules(&l.task),
                permission_mode: permission_mode(&cfg.agents.permission_mode),
                env: vec![
                    ("PABRICA_TASK_ID".into(), l.task.id.0.clone()),
                    ("PABRICA_ROW_ID".into(), l.row.id.0.clone()),
                    ("PABRICA_SESSION_ID".into(), l.session.id.0.clone()),
                ],
            };
            let msg = match deps.driver.start(spec).await {
                Ok(handle) => Internal::Launched {
                    session: l.session.id.clone(),
                    workspace,
                    handle,
                },
                Err(e) => fail(e.to_string()),
            };
            let _ = tx.send(msg);
        });
    }

    /// Runs after every message: reminders, the scheduling pass, then the outbox.
    async fn after(&mut self) {
        let now = self.now();
        self.state.fire_reminders(now);
        for a in self.state.plan() {
            if let Some(l) = self.state.begin(&a, now) {
                self.launch(l);
            }
        }
        self.flush().await;
    }

    async fn flush(&mut self) {
        self.flush_chats();
        let out = std::mem::take(&mut self.state.out);
        for e in out.effects {
            self.effect(e);
        }
        if !out.changes.is_empty()
            && let Err(e) = self.deps.store.apply(out.changes).await
        {
            tracing::error!("could not save engine state: {e}");
        }
        for ev in coalesce(out.events) {
            self.bus.publish(ev);
        }
        let orch = self.state.orchestrator();
        if self.last_orch.as_ref() != Some(&orch) {
            self.last_orch = Some(orch.clone());
            self.bus.publish(Event::OrchestratorChanged { state: orch });
        }
        let next = tracked(&self.state);
        self.tracked.send_if_modified(|t| {
            let changed = *t != next;
            *t = next;
            changed
        });
    }

    fn effect(&mut self, e: Effect) {
        match e {
            Effect::Control(s, msg) => {
                let stop = msg == AgentControl::Stop;
                if let Some(c) = self.controls.get(&s) {
                    let _ = c.send(msg);
                }
                if stop {
                    self.controls.remove(&s);
                    self.state.live.remove(&s);
                }
            }
            Effect::RemoveWorkspace(row) => {
                let deps = self.deps.clone();
                tokio::spawn(async move {
                    let cfg = deps.config.current();
                    let repo = row.repo.as_ref().and_then(|r| cfg.repo(r)).cloned();
                    if let Err(e) = deps.workspaces.remove(&row, repo.as_ref()).await {
                        tracing::warn!("could not remove the workspace of {}: {e}", row.id);
                    }
                });
            }
            Effect::Toast(n) => {
                let notifier = self.deps.notifier.clone();
                tokio::task::spawn_blocking(move || {
                    if let Err(e) = notifier.show(&n) {
                        tracing::warn!("{e}");
                    }
                });
            }
            Effect::Provider(action) => {
                let pr = match &action {
                    ProviderAction::MarkReady(pr) | ProviderAction::Merge { pr, .. } => pr.clone(),
                };
                if let Some(p) = self.provider(&pr.provider) {
                    let tx = self.tx.clone();
                    let ready = matches!(action, ProviderAction::MarkReady(_));
                    tokio::spawn(async move {
                        if let Err(e) = p.act(action).await {
                            tracing::warn!("provider action on {pr} failed: {e}");
                            if ready {
                                let error = e.to_string();
                                let _ = tx.send(Internal::MarkReadyFailed {
                                    pr,
                                    error,
                                    notify: true,
                                });
                            }
                        }
                    });
                } else {
                    self.state.marked_ready.remove(&pr);
                }
            }
            Effect::FetchPr(pr) => self.fetch_pr(pr, false, None),
            Effect::FetchWorkItem(wi) => {
                if let Some(p) = self.provider(&wi.provider) {
                    let tx = self.tx.clone();
                    tokio::spawn(async move {
                        if let Ok(d) = p.work_item_detail(&wi, false).await {
                            let _ = tx.send(Internal::WorkItemDetail(Box::new(d)));
                        }
                    });
                }
            }
        }
    }

    fn fetch_pr(&self, pr: PrRef, fresh: bool, reply: Option<ReplyTx>) {
        let Some(p) = self.provider(&pr.provider) else {
            if let Some(r) = reply {
                let _ = r.send(Err(EngineError::not_found(format!(
                    "provider {}",
                    pr.provider
                ))));
            }
            return;
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            match p.pr_detail(&pr, fresh).await {
                Ok(d) => {
                    let _ = tx.send(Internal::PrDetail(Box::new(d.clone())));
                    if let Some(r) = reply {
                        let _ = r.send(Ok(Reply::Pr(Box::new(d))));
                    }
                }
                Err(e) => {
                    if let Some(r) = reply {
                        let _ = r.send(Err(remote(e)));
                    }
                }
            }
        });
    }

    async fn command(&mut self, env: Envelope) {
        let Envelope { command, reply } = env;
        let now = self.now();
        use Command::*;
        let result: Result<Reply, EngineError> = match command {
            Search(q) => match self.deps.store.search(&q).await {
                Ok(Some(hits)) => Ok(Reply::SearchHits(hits)),
                _ => Ok(Reply::SearchHits(self.state.search_local(&q))),
            },
            SearchRemote { text, providers } => {
                let ps: Vec<Arc<dyn Provider>> = self
                    .providers
                    .iter()
                    .filter(|(id, _)| providers.is_empty() || providers.contains(id))
                    .map(|(_, l)| l.provider.clone())
                    .collect();
                tokio::spawn(async move {
                    let all = futures::future::join_all(ps.iter().map(|p| p.search(&text))).await;
                    let hits = all.into_iter().filter_map(Result::ok).flatten().collect();
                    let _ = reply.send(Ok(Reply::RemoteHits(hits)));
                });
                return;
            }
            SessionTranscript { id, after } => self
                .deps
                .store
                .transcript(&id, after)
                .await
                .map(Reply::Transcript)
                .map_err(|e| EngineError::new(ErrorCode::Internal, e.to_string())),
            PrGet { pr, fresh } => return self.fetch_pr(pr, fresh, Some(reply)),
            PrRefresh { pr } => {
                self.fetch_pr(pr, true, None);
                Ok(Reply::Ok)
            }
            PrMarkReady { pr } => {
                // The UI sends `task.close` then `pr.mark_ready`; the second must not act again.
                if !self.state.needs_mark_ready(&pr) {
                    Ok(Reply::Ok)
                } else {
                    if self.provider(&pr.provider).is_some() {
                        self.state.marked_ready.insert(pr.clone());
                    }
                    return self.act(ProviderAction::MarkReady(pr), reply, None);
                }
            }
            PrMerge { pr, method } => {
                // Only the human merges (D11): every merge waits for an `app.confirm`.
                let id = NotificationId::new().0;
                self.bus.publish(Event::ConfirmRequest {
                    id: id.clone(),
                    title: format!("Merge {} #{}?", pr.repo, pr.number),
                    command: Box::new(PrMerge {
                        pr: pr.clone(),
                        method,
                    }),
                });
                self.confirms.insert(id, (pr, method, reply));
                return;
            }
            AppConfirm { id, allow } => match self.confirms.remove(&id) {
                Some((pr, method, waiting)) => {
                    if allow {
                        let merged = IntegrationEvent::new(
                            EntityRef::Pr(pr.clone()),
                            EventKind::PrMerged,
                            now,
                        );
                        self.act(ProviderAction::Merge { pr, method }, waiting, Some(merged));
                    } else {
                        let _ = waiting.send(Err(EngineError::new(
                            ErrorCode::Denied,
                            "The merge was not confirmed",
                        )));
                    }
                    Ok(Reply::Ok)
                }
                None => Err(EngineError::not_found(format!("confirmation {id}"))),
            },
            WorkItemGet { wi, fresh } => {
                let Some(p) = self.provider(&wi.provider) else {
                    let _ = reply.send(Err(EngineError::not_found(format!(
                        "provider {}",
                        wi.provider
                    ))));
                    return;
                };
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let r = p.work_item_detail(&wi, fresh).await.map_err(remote);
                    if let Ok(d) = &r {
                        let _ = tx.send(Internal::WorkItemDetail(Box::new(d.clone())));
                    }
                    let _ = reply.send(r.map(|d| Reply::WorkItem(Box::new(d))));
                });
                return;
            }
            ConfigGet => serde_json::to_value(&*self.deps.config.current())
                .map(Reply::Config)
                .map_err(|e| EngineError::new(ErrorCode::Internal, e.to_string())),
            ConfigPatch { patch } => {
                let r = self.deps.config.patch(patch).await;
                self.config_applied(r)
            }
            ConfigProblems => Ok(Reply::ConfigProblems(self.deps.config.problems())),
            SecretSet { key, value } => {
                let r = self.secrets(|s| s.set(&key, &value).map(|_| Reply::Ok));
                self.reconcile_providers();
                r
            }
            SecretDelete { key } => {
                let r = self.secrets(|s| s.delete(&key).map(|_| Reply::Ok));
                self.reconcile_providers();
                r
            }
            SecretStatus { keys } => {
                let keys = if keys.is_empty() {
                    let cfg = self.deps.config.current();
                    cfg.integrations.ids().iter().map(secret_key_for).collect()
                } else {
                    keys
                };
                self.secrets(|s| {
                    keys.into_iter()
                        .map(|key| {
                            s.get(&key).map(|v| SecretState {
                                set: v.is_some(),
                                key,
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()
                        .map(Reply::Secrets)
                })
            }
            ThemeList => self.themes(|t| Ok::<_, String>(Reply::Themes(t.list()))),
            ThemeGet { name } => {
                let name = name.unwrap_or_else(|| self.active_theme());
                self.themes(|t| t.load(&name).map(|th| Reply::Theme(Box::new(th))))
            }
            ThemeSave(theme) => {
                self.themes(|t| t.save(&theme).map(|path| Reply::ThemeSaved { path }))
            }
            ThemeSet { name } => {
                match self.themes(|t| t.load(&name).map(|th| Reply::Theme(Box::new(th)))) {
                    Ok(Reply::Theme(theme)) => {
                        let r = self.deps.config.set("app.theme", name.into()).await;
                        let r = self.config_applied(r);
                        if r.is_ok() {
                            self.state.out.events.push(Event::ThemeChanged { theme });
                        }
                        r
                    }
                    other => other,
                }
            }
            AutostartGet => self
                .deps
                .autostart
                .is_enabled()
                .map(|enabled| Reply::Autostart { enabled })
                .map_err(|e| EngineError::new(ErrorCode::Internal, e.to_string())),
            AutostartSet { enabled } => match self.deps.autostart.set_enabled(enabled) {
                Ok(()) => {
                    let r = self
                        .deps
                        .config
                        .set("app.launch_at_login", enabled.into())
                        .await;
                    self.config_applied(r)
                }
                Err(e) => Err(EngineError::new(ErrorCode::Internal, e.to_string())),
            },
            AttachmentAdd { todo, name, bytes } => self.attach(todo, name, bytes).await,
            IntegrationTest { draft } => {
                let deps = self.deps.clone();
                tokio::spawn(async move {
                    let cfg = deps.config.current();
                    let secrets = deps.secrets.as_deref();
                    let connector = deps.connector.as_ref();
                    let r = crate::connect::test_draft(connector, secrets, &cfg, &draft)
                        .await
                        .map(Reply::Identity)
                        .map_err(|m| EngineError::new(ErrorCode::Remote, m));
                    let _ = reply.send(r);
                });
                return;
            }
            IntegrationStatus => Ok(self.integration_status()),
            CacheClear => self
                .deps
                .store
                .clear_http_cache()
                .await
                .map(|_| Reply::Ok)
                .map_err(|e| EngineError::new(ErrorCode::Internal, e.to_string())),
            ChatList => Ok(self.chats.list()),
            ChatCreate => Ok(self.chats.create(now)),
            ChatGet { id } => self.chats.get(&id),
            ChatSend {
                chat,
                text,
                context,
            } => self.chats.send(&chat, text, context, now),
            ChatConfirm {
                chat,
                call_id,
                allow,
            } => self.chats.confirm(&chat, &call_id, allow),
            ChatStop { chat } => self.chats.stop(&chat, now),
            ChatDelete { id } => self.chats.delete(&id),
            ChatSetAllowWrites { chat, allow } => self.chats.set_allow_writes(&chat, allow, now),
            EventsSubscribe { .. } => Err(EngineError::unsupported(command.method())),
            TerminalOpen { target, size } => self.open_terminal(target, size, now).await,
            TerminalInput { id, bytes } => self.to_terminal(id, PtyInput::Bytes(bytes)),
            TerminalResize { id, size } => {
                let r = self.to_terminal(id, PtyInput::Resize(size));
                // The view has subscribed by its first resize; release what was buffered.
                if let Some(ready) = self.terminals.get_mut(&id).and_then(|t| t.ready.take()) {
                    let _ = ready.send(());
                }
                r
            }
            TerminalClose { id } => self.to_terminal(id, PtyInput::Kill),
            other => self.state.handle(other, now),
        };
        let _ = reply.send(result);
    }

    /// Runs a provider action off the loop; `then` is fed back in when it succeeds.
    fn act(&self, action: ProviderAction, reply: ReplyTx, then: Option<IntegrationEvent>) {
        let pr = match &action {
            ProviderAction::MarkReady(pr) | ProviderAction::Merge { pr, .. } => pr.clone(),
        };
        let Some(p) = self.provider(&pr.provider) else {
            let _ = reply.send(Err(EngineError::not_found(format!(
                "provider {}",
                pr.provider
            ))));
            return;
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let ready = matches!(action, ProviderAction::MarkReady(_));
            let r = p.act(action).await.map_err(remote);
            if ready && let Err(e) = &r {
                let error = e.message.clone();
                let _ = tx.send(Internal::MarkReadyFailed {
                    pr,
                    error,
                    notify: false,
                });
            }
            if r.is_ok()
                && let Some(ev) = then
            {
                let _ = tx.send(Internal::Integration(vec![ev]));
            }
            let _ = reply.send(r.map(|_| Reply::Ok));
        });
    }

    /// Live health, plus a line for each configured account that is not connected.
    fn integration_status(&self) -> Reply {
        let mut list: Vec<IntegrationHealth> = self.state.health.values().cloned().collect();
        for id in self.deps.config.current().integrations.ids() {
            if list.iter().any(|h| h.id == id) {
                continue;
            }
            let running = self.provider(&id).is_some();
            let (state, message) = if running {
                (HealthState::Unreachable, "Not checked yet")
            } else {
                (HealthState::AuthFailed, "Not connected: save a token")
            };
            let identity = self
                .state
                .identities
                .iter()
                .find(|i| i.provider == id)
                .map(|i| i.login.clone());
            list.push(IntegrationHealth {
                id,
                state,
                identity,
                last_poll: None,
                rate: None,
                message: Some(message.into()),
            });
        }
        list.sort_by(|a, b| a.id.cmp(&b.id));
        Reply::Integrations(list)
    }

    fn config_applied(
        &mut self,
        r: Result<Arc<pabrica_config::Config>, pabrica_config::ConfigError>,
    ) -> Result<Reply, EngineError> {
        match r {
            Ok(c) => {
                self.state.apply_config(&c);
                self.state.out.events.push(Event::ConfigChanged);
                self.reconcile_providers();
                Ok(Reply::Ok)
            }
            Err(e) => Err(EngineError::new(ErrorCode::InvalidParams, e.to_string())),
        }
    }

    fn active_theme(&self) -> String {
        let cfg = self.deps.config.current();
        cfg.app.theme.name_for(Appearance::Dark).to_owned()
    }

    fn secrets<E: std::fmt::Display>(
        &self,
        f: impl FnOnce(&dyn SecretStore) -> Result<Reply, E>,
    ) -> Result<Reply, EngineError> {
        let s = self
            .deps
            .secrets
            .as_ref()
            .ok_or_else(|| EngineError::unsupported("secret"))?;
        f(s.as_ref()).map_err(|e| EngineError::new(ErrorCode::Internal, e.to_string()))
    }

    fn themes<E: std::fmt::Display>(
        &self,
        f: impl FnOnce(&dyn ThemeApi) -> Result<Reply, E>,
    ) -> Result<Reply, EngineError> {
        let t = self
            .deps
            .themes
            .as_ref()
            .ok_or_else(|| EngineError::unsupported("theme"))?;
        f(t.as_ref()).map_err(|e| EngineError::new(ErrorCode::NotFound, e.to_string()))
    }

    async fn attach(
        &mut self,
        todo: TodoId,
        name: String,
        bytes: Vec<u8>,
    ) -> Result<Reply, EngineError> {
        if !self.state.todos.iter().any(|t| t.id == todo) {
            return Err(EngineError::not_found(format!("todo {todo}")));
        }
        // Keep only the file name, so a name can never climb out of the folder.
        let file = std::path::Path::new(&name)
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .filter(|f| !f.is_empty())
            .ok_or_else(|| EngineError::new(ErrorCode::InvalidParams, "bad file name"))?;
        let dir = self
            .deps
            .options
            .data_dir
            .join("attachments")
            .join(todo.as_str());
        let io = |e: std::io::Error| EngineError::new(ErrorCode::Internal, e.to_string());
        tokio::fs::create_dir_all(&dir).await.map_err(io)?;
        tokio::fs::write(dir.join(&file), bytes).await.map_err(io)?;
        Ok(Reply::Attachment {
            url: format!("attachment://{todo}/{file}"),
        })
    }
}

/// What the poller should watch: PRs of rows in flight are hot.
fn tracked(s: &State) -> Tracked {
    let hot = crate::scheduler::in_flight_rows(&s.tasks);
    let mut t = Tracked::default();
    for r in s.rows.iter().filter(|r| r.is_open()) {
        if let Some(pr) = &r.pr {
            if hot.contains(&r.id) {
                t.hot_prs.push(pr.clone());
            } else {
                t.cold_prs.push(pr.clone());
            }
        }
        if let Some(wi) = &r.work_item {
            t.work_items.push(wi.clone());
        }
    }
    let open: std::collections::HashSet<&RowId> = s
        .rows
        .iter()
        .filter(|r| r.is_open())
        .map(|r| &r.id)
        .collect();
    for task in s.tasks.iter().filter(|k| open.contains(&k.row_id)) {
        if let Some(url) = crate::events::issue_url_of(task)
            && !t.issues.iter().any(|u| u == url)
        {
            t.issues.push(url.to_owned());
        }
    }
    t
}

/// One `Changed` per topic, with the refs merged, so the UI refetches once.
fn coalesce(events: Vec<Event>) -> Vec<Event> {
    let mut out: Vec<Event> = Vec::new();
    for ev in events {
        if let Event::Changed { topic, refs } = &ev
            && let Some(Event::Changed { refs: have, .. }) = out
                .iter_mut()
                .find(|e| matches!(e, Event::Changed { topic: t, .. } if t == topic))
        {
            for r in refs {
                if !have.contains(r) {
                    have.push(r.clone());
                }
            }
            continue;
        }
        if matches!(ev, Event::NotificationsChanged) && out.contains(&ev) {
            continue;
        }
        out.push(ev);
    }
    out
}

impl Core {
    fn to_terminal(&self, id: TerminalId, input: PtyInput) -> Result<Reply, EngineError> {
        let t = self
            .terminals
            .get(&id)
            .ok_or_else(|| EngineError::not_found(id.to_string()))?;
        // A send after the child exited is harmless; `TerminalExited` follows.
        let _ = t.input.send(input);
        Ok(Reply::Ok)
    }

    async fn open_terminal(
        &mut self,
        target: TerminalTarget,
        size: PtySize,
        now: Timestamp,
    ) -> Result<Reply, EngineError> {
        let internal = |e: String| EngineError::new(ErrorCode::Internal, e);
        let (spec, session) = match target {
            TerminalTarget::Session { id } => {
                let t = self.state.take_over(&id, now)?;
                let claude = self
                    .deps
                    .config
                    .current()
                    .agents
                    .claude_path
                    .as_ref()
                    .map_or_else(|| "claude".to_owned(), |p| p.to_string_lossy().into_owned());
                let mut spec = PtySpec::claude_resume(claude, &t.claude_id, t.cwd, size);
                spec.env = t.env;
                (spec, Some(id))
            }
            TerminalTarget::Shell { row } => {
                let r = self.state.row(&row)?.clone();
                let cfg = self.deps.config.current();
                let repo = r.repo.as_ref().and_then(|id| cfg.repo(id));
                let ws = self
                    .deps
                    .workspaces
                    .ensure(&r, repo)
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                let mut spec = PtySpec::shell(ws.path, size);
                spec.env = vec![("PABRICA_ROW_ID".into(), row.to_string())];
                (spec, None)
            }
        };
        let pty = match self.deps.ptys.spawn(spec) {
            Ok(p) => p,
            Err(e) => {
                if let Some(s) = &session {
                    self.state.hand_back(s, now);
                }
                return Err(internal(e));
            }
        };
        let id = TerminalId(self.next_terminal);
        self.next_terminal += 1;
        let (ready_tx, mut ready_rx) = tokio::sync::oneshot::channel::<()>();
        let (bus, tx, output, exited) = (self.bus.clone(), self.tx.clone(), pty.output, pty.exited);
        tokio::spawn(async move {
            let out = |bytes| Event::TerminalOutput { id, bytes };
            let (mut buf, mut waiting) = (Vec::new(), true);
            loop {
                tokio::select! {
                    _ = &mut ready_rx, if waiting => {
                        waiting = false;
                        buf.drain(..).for_each(|b| bus.publish(out(b)));
                    }
                    chunk = output.recv_async() => match chunk {
                        Ok(b) if waiting => buf.push(b),
                        Ok(b) => bus.publish(out(b)),
                        Err(_) => break,
                    },
                }
            }
            buf.into_iter().for_each(|b| bus.publish(out(b)));
            let code = exited.recv_async().await.ok().flatten();
            bus.publish(Event::TerminalExited { id, code });
            let _ = tx.send(Internal::TerminalGone(id));
        });
        self.terminals.insert(
            id,
            Term {
                input: pty.input,
                ready: Some(ready_tx),
                session,
            },
        );
        Ok(Reply::Terminal { id })
    }
}

impl Core {
    /// Moves what the chats produced into the outbox, and sends or starts their processes.
    fn flush_chats(&mut self) {
        let out = std::mem::take(&mut self.chats.out);
        self.state.out.changes.extend(out.changes);
        self.state.out.events.extend(out.events);
        for (chat, msg) in out.controls {
            let stop = msg == AgentControl::Stop;
            if let Some((_, c)) = self.chat_controls.get(&chat) {
                let _ = c.send(msg);
            }
            if stop {
                self.chat_controls.remove(&chat);
            }
        }
        for l in out.launches {
            self.launch_chat(l);
        }
    }

    fn launch_chat(&self, l: ChatLaunch) {
        let (deps, tx) = (self.deps.clone(), self.tx.clone());
        tokio::spawn(async move {
            let cfg = deps.config.current();
            // Chats run in a scratch folder: they read and change pabrica, not code.
            let cwd = deps.options.data_dir.join("chat");
            if let Err(e) = tokio::fs::create_dir_all(&cwd).await {
                tracing::warn!("could not create the chat folder: {e}");
            }
            let spec = SessionSpec {
                session: l.session,
                resume: l.resume,
                cwd,
                model: crate::chat::chat_model(&cfg.agents.chat_model),
                prompt: l.prompt,
                system_append: crate::chat::system_prompt(),
                permission_mode: PermissionMode::Default,
                env: vec![("PABRICA_CHAT_ID".into(), l.chat.0.clone())],
            };
            let (chat, epoch) = (l.chat, l.epoch);
            let msg = match deps.driver.start(spec).await {
                Ok(handle) => Internal::ChatLaunched {
                    chat,
                    epoch,
                    handle,
                },
                Err(e) => Internal::ChatLaunchFailed {
                    chat,
                    epoch,
                    error: e.to_string(),
                },
            };
            let _ = tx.send(msg);
        });
    }

    fn chat_launched(&mut self, chat: ChatId, epoch: u64, handle: SessionHandle) {
        if !self.chats.launched(&chat, epoch) {
            // The chat was deleted, or a newer process replaced this one.
            let _ = handle.control.send(AgentControl::Stop);
            return;
        }
        self.chat_controls
            .insert(chat.clone(), (epoch, handle.control));
        let (tx, events) = (self.tx.clone(), handle.events);
        tokio::spawn(async move {
            while let Ok(event) = events.recv_async().await {
                let _ = tx.send(Internal::ChatEvent {
                    chat: chat.clone(),
                    epoch,
                    event,
                });
            }
            let _ = tx.send(Internal::ChatGone { chat, epoch });
        });
    }
}
