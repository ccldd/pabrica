//! Spawns `claude` in stream-json mode and drives one session. Owned by stream S6.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use pabrica_core::{ModelUsage, SessionId};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::session::run_session;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionMode {
    /// The CLI's own default: no flag is passed.
    #[default]
    Default,
    AcceptEdits,
    Plan,
    BypassPermissions,
}

impl PermissionMode {
    /// The `--permission-mode` value, or None to leave the CLI default.
    pub fn cli_value(self) -> Option<&'static str> {
        match self {
            PermissionMode::Default => None,
            PermissionMode::AcceptEdits => Some("acceptEdits"),
            PermissionMode::Plan => Some("plan"),
            PermissionMode::BypassPermissions => Some("bypassPermissions"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionSpec {
    pub session: SessionId,
    /// A stored Claude session id to `--resume`.
    pub resume: Option<String>,
    pub cwd: PathBuf,
    /// A CLI model alias such as `opus` or `fable`, or a full model name.
    pub model: String,
    /// The first user turn. Empty sends nothing until the caller does.
    pub prompt: String,
    pub system_append: String,
    pub permission_mode: PermissionMode,
    /// Code from someone else (a PR I review): read-only tools, no repo settings, hooks or MCP.
    pub untrusted: bool,
    pub env: Vec<(String, String)>,
}

pub struct SessionHandle {
    pub events: flume::Receiver<AgentEvent>,
    /// Send a user turn, answer a permission request, interrupt, or stop.
    pub control: flume::Sender<AgentControl>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AgentEvent {
    /// Always the first event that carries data. Save the id at once.
    Started {
        claude_session_id: String,
    },
    AssistantText(String),
    ToolUse {
        name: String,
        summary: String,
    },
    /// The session pauses until `AgentControl::PermissionReply`.
    PermissionRequest {
        request_id: String,
        tool: String,
        input: serde_json::Value,
    },
    /// Claude used its ask-the-user tool. The session pauses until `AgentControl::Answer`.
    Question {
        request_id: String,
        text: String,
        input: serde_json::Value,
    },
    Usage {
        context_tokens: u64,
        context_limit: u64,
        cost_usd: f64,
    },
    /// A turn ended. If the agent did not report through the API, the engine asks the human (D9).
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
    /// Answers a `Question`.
    Answer {
        request_id: String,
        text: String,
    },
    /// Stops the current turn; the process stays up for the next message.
    Interrupt,
    /// Ends the process.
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

/// The command line for one session.
#[derive(Clone, Debug, PartialEq)]
pub struct LaunchSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
}

/// A started process with piped stdio.
pub struct ProcessIo {
    pub stdin: Box<dyn AsyncWrite + Send + Unpin>,
    pub stdout: Box<dyn AsyncRead + Send + Unpin>,
    pub child: Box<dyn ChildProcess>,
}

#[async_trait]
pub trait ChildProcess: Send {
    async fn wait(&mut self) -> std::io::Result<Option<i32>>;
    fn start_kill(&mut self) -> std::io::Result<()>;
}

/// Starts processes. Tests swap in a fake that never runs `claude`.
pub trait Launcher: Send + Sync {
    fn launch(&self, spec: &LaunchSpec) -> Result<ProcessIo, AgentError>;
}

/// Spawns real processes with tokio.
#[derive(Clone, Copy, Debug, Default)]
pub struct TokioLauncher;

impl Launcher for TokioLauncher {
    fn launch(&self, spec: &LaunchSpec) -> Result<ProcessIo, AgentError> {
        use std::process::Stdio;
        use tokio::io::AsyncBufReadExt;

        let mut cmd = tokio::process::Command::new(&spec.program);
        cmd.args(&spec.args)
            .current_dir(&spec.cwd)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // No console window flashes up from the GUI.
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000);
        let mut child = cmd.spawn()?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(AgentError::Other("claude stdio was not piped".into()));
        };
        tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::debug!(target: "claude_stderr", "{line}");
            }
        });
        Ok(ProcessIo {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            child: Box::new(TokioChild(child)),
        })
    }
}

struct TokioChild(tokio::process::Child);

#[async_trait]
impl ChildProcess for TokioChild {
    async fn wait(&mut self) -> std::io::Result<Option<i32>> {
        Ok(self.0.wait().await?.code())
    }

    fn start_kill(&mut self) -> std::io::Result<()> {
        self.0.start_kill()
    }
}

/// What each model used in one turn of a session, from its result message.
#[derive(Clone, Debug, PartialEq)]
pub struct TurnUsage {
    pub session: SessionId,
    pub models: Vec<ModelUsage>,
}

/// Where [`ClaudeDriver`] sends [`TurnUsage`]. A side channel, so `AgentEvent` stays as is.
pub type UsageSink = flume::Sender<TurnUsage>;

/// Runs Claude Code sessions through the `claude` CLI.
#[derive(Clone)]
pub struct ClaudeDriver {
    program: PathBuf,
    launcher: Arc<dyn Launcher>,
    usage: Option<UsageSink>,
}

impl ClaudeDriver {
    /// Uses `program` if given (config `agents.claude_path`), else `claude` on PATH.
    pub fn locate(program: Option<PathBuf>) -> Result<Self, AgentError> {
        let program = match program {
            Some(p) => p,
            None => which::which("claude").map_err(|e| AgentError::NotFound(e.to_string()))?,
        };
        Ok(Self::with_launcher(program, Arc::new(TokioLauncher)))
    }

    pub fn with_launcher(program: PathBuf, launcher: Arc<dyn Launcher>) -> Self {
        Self {
            program,
            launcher,
            usage: None,
        }
    }

    /// Sends every turn's usage to `sink` (DECISIONS U3).
    pub fn with_usage_sink(mut self, sink: UsageSink) -> Self {
        self.usage = Some(sink);
        self
    }

    pub fn launch_spec(&self, spec: &SessionSpec) -> LaunchSpec {
        LaunchSpec {
            program: self.program.clone(),
            args: claude_args(spec),
            cwd: spec.cwd.clone(),
            env: spec.env.clone(),
        }
    }
}

#[async_trait]
impl AgentDriver for ClaudeDriver {
    async fn start(&self, spec: SessionSpec) -> Result<SessionHandle, AgentError> {
        let io = self.launcher.launch(&self.launch_spec(&spec))?;
        let (ev_tx, events) = flume::unbounded();
        let (control, ctl_rx) = flume::unbounded();
        let usage = self.usage.clone().map(|s| (spec.session.clone(), s));
        tokio::spawn(run_session(io, spec.prompt, ev_tx, ctl_rx, usage));
        Ok(SessionHandle { events, control })
    }
}

/// Flags for a session in someone else's code: no repo `.claude/`, CLAUDE.md, hooks or MCP
/// servers, and only read tools plus Bash, whose every call comes to pabrica to decide.
pub const UNTRUSTED_ARGS: [&str; 5] = [
    "--restricted",
    "--safe-mode",
    "--strict-mcp-config",
    "--tools",
    "Read,Grep,Glob,Bash",
];

/// The CLI arguments for a session. The prompt goes over stdin, not argv.
pub fn claude_args(spec: &SessionSpec) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--permission-prompt-tool",
        "stdio",
        "--model",
    ]
    .map(String::from)
    .into();
    a.push(spec.model.clone());
    if let Some(id) = &spec.resume {
        a.extend(["--resume".into(), id.clone()]);
    }
    if spec.untrusted {
        // Never acceptEdits or bypass here, whatever the config says.
        a.extend(UNTRUSTED_ARGS.map(String::from));
    } else if let Some(mode) = spec.permission_mode.cli_value() {
        a.extend(["--permission-mode".into(), mode.into()]);
    }
    if !spec.system_append.is_empty() {
        a.extend(["--append-system-prompt".into(), spec.system_append.clone()]);
    }
    a
}

/// Replays scripted events, for orchestrator tests.
///
/// Each `start` takes the next script. Specs and control messages are recorded.
#[derive(Clone, Default)]
pub struct FakeDriver {
    inner: Arc<Mutex<FakeState>>,
}

#[derive(Default)]
struct FakeState {
    scripts: std::collections::VecDeque<Vec<AgentEvent>>,
    started: Vec<SessionSpec>,
    controls: Vec<flume::Receiver<AgentControl>>,
}

impl FakeDriver {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues the events the next started session emits. They are sent at once.
    pub fn push_script(&self, events: Vec<AgentEvent>) {
        self.lock().scripts.push_back(events);
    }

    /// Every spec passed to `start`, in order.
    pub fn started(&self) -> Vec<SessionSpec> {
        self.lock().started.clone()
    }

    /// Control messages sent so far to the `n`th started session.
    pub fn controls(&self, n: usize) -> Vec<AgentControl> {
        self.lock()
            .controls
            .get(n)
            .map(|rx| rx.drain().collect())
            .unwrap_or_default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, FakeState> {
        // A poisoned lock only means a test already panicked.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[async_trait]
impl AgentDriver for FakeDriver {
    async fn start(&self, spec: SessionSpec) -> Result<SessionHandle, AgentError> {
        let mut st = self.lock();
        let script = st.scripts.pop_front().unwrap_or_default();
        st.started.push(spec);
        let (ev_tx, events) = flume::unbounded();
        for e in script {
            let _ = ev_tx.send(e);
        }
        let (control, ctl_rx) = flume::unbounded();
        st.controls.push(ctl_rx);
        // Dropping the sender closes the stream once the script is read.
        drop(ev_tx);
        Ok(SessionHandle { events, control })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> SessionSpec {
        SessionSpec {
            session: SessionId::from("ses_1"),
            resume: Some("abc".into()),
            cwd: PathBuf::from("."),
            model: "opus".into(),
            prompt: "go".into(),
            system_append: "rules".into(),
            permission_mode: PermissionMode::AcceptEdits,
            untrusted: false,
            env: vec![],
        }
    }

    #[test]
    fn args_carry_model_resume_mode_and_rules() {
        let a = claude_args(&spec()).join(" ");
        assert!(
            a.starts_with("-p --input-format stream-json --output-format stream-json --verbose")
        );
        assert!(a.contains("--permission-prompt-tool stdio"));
        assert!(a.contains("--model opus"));
        assert!(a.contains("--resume abc"));
        assert!(a.contains("--permission-mode acceptEdits"));
        assert!(a.ends_with("--append-system-prompt rules"));
    }

    #[test]
    fn untrusted_sessions_drop_accept_edits_and_repo_settings() {
        let mut s = spec();
        s.untrusted = true;
        s.permission_mode = PermissionMode::BypassPermissions;
        let a = claude_args(&s).join(" ");
        assert!(!a.contains("--permission-mode"));
        assert!(a.contains("--restricted --safe-mode --strict-mcp-config"));
        assert!(a.contains("--tools Read,Grep,Glob,Bash"));
    }

    #[test]
    fn default_mode_and_fresh_session_add_no_flags() {
        let mut s = spec();
        s.resume = None;
        s.permission_mode = PermissionMode::Default;
        s.system_append.clear();
        let a = claude_args(&s).join(" ");
        assert!(!a.contains("--resume") && !a.contains("--permission-mode"));
        assert!(!a.contains("--append-system-prompt"));
    }

    #[tokio::test]
    async fn fake_driver_replays_and_records() {
        let fake = FakeDriver::new();
        fake.push_script(vec![
            AgentEvent::Started {
                claude_session_id: "c1".into(),
            },
            AgentEvent::Exited { code: Some(0) },
        ]);
        let h = fake.start(spec()).await.unwrap();
        h.control.send(AgentControl::Stop).unwrap();
        let ev: Vec<_> = h.events.iter().collect();
        assert_eq!(ev.len(), 2);
        assert_eq!(fake.started()[0].model, "opus");
        assert_eq!(fake.controls(0), vec![AgentControl::Stop]);
    }
}
