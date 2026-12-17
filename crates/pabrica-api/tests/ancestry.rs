//! The server sees who connects: a grandchild's process chain over a real pipe, and a refusal
//! for token-less calls from under an agent process. Windows only.
#![cfg(windows)]

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use interprocess::local_socket::{GenericNamespaced, ListenerOptions, Stream, prelude::*};
use pabrica_api::{ApiClient, Caller, peer_pid, spawn_server};
use pabrica_core::AgentProcesses;
use pabrica_core::fixtures::FakeEngine;

const PROBE: &str = "PABRICA_PROBE_SOCKET";
const RAW: &str = "PABRICA_PROBE_RAW";
const MIDDLE: &str = "PABRICA_PROBE_MIDDLE";
const ORPHAN: &str = "PABRICA_PROBE_ORPHAN";
const LEAVE: &str = "PABRICA_PROBE_LEAVE";
const PROBE_ARGS: [&str; 4] = ["--exact", "probe_child", "--nocapture", "--test-threads=1"];

fn pipe() -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    format!("pabrica-ancestry-{}-{n}", std::process::id())
}

/// The child side. Does nothing unless a test below runs this binary with `PROBE` set.
#[test]
fn probe_child() {
    let Ok(sock) = std::env::var(PROBE) else {
        return;
    };
    if std::env::var_os(MIDDLE).is_some() {
        // Start the real probe and exit at once, like a Git Bash fork; not waiting is the point.
        #[allow(clippy::zombie_processes)]
        Command::new(std::env::current_exe().unwrap())
            .args(PROBE_ARGS)
            .env_remove(MIDDLE)
            .env(ORPHAN, "1")
            .spawn()
            .unwrap();
        return;
    }
    if std::env::var_os(ORPHAN).is_some() {
        // Connect only once the parent is gone, so the parent walk cannot reach the agent.
        let gone = || {
            let c = Caller::of_pid(std::process::id());
            c.chain.get(1).is_none_or(|p| p.started.is_none())
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !gone() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    if let Ok(req) = std::env::var(LEAVE) {
        // Writes a request with no newline and exits: the server reads it only at EOF.
        let name = sock.as_str().to_ns_name::<GenericNamespaced>().unwrap();
        let mut s = Stream::connect(name).unwrap();
        std::io::Write::write_all(&mut s, req.as_bytes()).unwrap();
        return;
    }
    if std::env::var_os(RAW).is_some() {
        let name = sock.as_str().to_ns_name::<GenericNamespaced>().unwrap();
        let mut s = Stream::connect(name).unwrap();
        let _ = s.read_to_end(&mut Vec::new());
        return;
    }
    let r =
        ApiClient::connect(&sock).and_then(|mut c| c.request("version", serde_json::Value::Null));
    match r {
        Ok(r) => {
            let code = r.error.map(|e| format!("{:?}", e.code)).unwrap_or_default();
            println!("PROBE ok={} code={code}", r.ok);
        }
        Err(e) => println!("PROBE error={e}"),
    }
}

/// Runs `probe_child` as a grandchild: this test -> cmd -> test binary. Returns the cmd process.
fn spawn_probe(sock: &str, raw: bool, token: Option<&str>) -> Child {
    let exe = std::env::current_exe().unwrap();
    let mut c = Command::new("cmd");
    c.arg("/C")
        .arg(exe)
        .args(PROBE_ARGS)
        .env(PROBE, sock)
        .env_remove("PABRICA_SESSION_ID")
        .env_remove("PABRICA_SESSION_TOKEN")
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if raw {
        c.env(RAW, "1");
    }
    if let Some(t) = token {
        c.env("PABRICA_SESSION_TOKEN", t);
    }
    c.spawn().unwrap()
}

fn probe_says(child: Child) -> String {
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.find("PROBE ").map(|i| l[i..].to_owned()))
        .unwrap_or_default()
}

#[test]
fn the_server_sees_the_clients_whole_chain() {
    let sock = pipe();
    let name = sock.as_str().to_ns_name::<GenericNamespaced>().unwrap();
    let listener = ListenerOptions::new().name(name).create_sync().unwrap();
    let mut cmd = spawn_probe(&sock, true, None);
    let conn = listener.accept().unwrap();
    let pid = peer_pid(&conn).unwrap().unwrap();
    let chain: Vec<u32> = Caller::of_pid(pid).chain.iter().map(|p| p.pid).collect();
    drop(conn);
    cmd.wait().unwrap();
    assert_ne!(pid, cmd.id());
    assert_eq!(chain[..3], [pid, cmd.id(), std::process::id()], "{chain:?}");
}

#[test]
fn a_tokenless_call_from_under_an_agent_is_refused() {
    let engine = FakeEngine::start();
    let agents = AgentProcesses::shared();
    let sock = pipe();
    spawn_server(engine, &sock).unwrap();

    let ok = "PROBE ok=true code=";
    // No agents: a plain client.
    assert_eq!(probe_says(spawn_probe(&sock, false, None)), ok);

    // An unrelated agent process changes nothing.
    agents.insert("ses_other".into(), u32::MAX - 1);
    assert_eq!(probe_says(spawn_probe(&sock, false, None)), ok);

    // This test process stands in for the agent: its grandchild is refused without a token.
    agents.insert("ses_a".into(), std::process::id());
    assert_eq!(
        probe_says(spawn_probe(&sock, false, None)),
        "PROBE ok=false code=Forbidden"
    );
    // With one, it goes on to the engine (which checks the token; the fake does not).
    assert_eq!(probe_says(spawn_probe(&sock, false, Some("t"))), ok);
    agents.remove(&"ses_a".into());
    agents.remove(&"ses_other".into());
}

#[test]
fn a_request_left_by_a_client_that_exited_is_refused() {
    let engine = FakeEngine::start();
    let agents = AgentProcesses::shared();
    let sock = pipe();
    spawn_server(engine.clone(), &sock).unwrap();
    let req = r#"{"id":1,"method":"todo.create","params":{"title":"left behind"}}"#;
    // The agent is `cmd`, registered by pid only (no job) before it runs.
    let mut c = Command::new("cmd");
    c.arg("/C")
        .arg(std::env::current_exe().unwrap())
        .args(PROBE_ARGS)
        .env(PROBE, &sock)
        .env(LEAVE, req)
        .env_remove("PABRICA_SESSION_ID")
        .env_remove("PABRICA_SESSION_TOKEN")
        .stdout(Stdio::null());
    pabrica_agents::contain::prepare_contained(&mut c);
    let mut agent = c.spawn().unwrap();
    let _job = pabrica_agents::contain::contain(agent.id()).unwrap();
    agents.insert("ses_leave".into(), agent.id());
    pabrica_agents::contain::resume(agent.id()).unwrap();
    agent.wait().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    agents.remove(&"ses_leave".into());
    // Before the fix the server walked the chain at the first line, after the client was gone,
    // found nothing and let it through as plain.
    let todos = engine
        .call_blocking(
            pabrica_core::Command::from_method("todo.list", serde_json::json!({})).unwrap(),
        )
        .unwrap();
    assert!(!format!("{todos:?}").contains("left behind"), "{todos:?}");
}

/// An agent in a job runs `cmd /C` -> a middle process that starts the probe and exits first.
/// Returns the agent pid, its job, and the agent, whose stdout carries the probe's verdict.
fn orphan_under_a_job(
    sock: &str,
    token: Option<&str>,
) -> (u32, std::sync::Arc<dyn pabrica_core::ProcessGroup>, Child) {
    let mut c = Command::new("cmd");
    c.arg("/C")
        .arg(std::env::current_exe().unwrap())
        .args(PROBE_ARGS)
        .env(PROBE, sock)
        .env(MIDDLE, "1")
        .env_remove("PABRICA_SESSION_ID")
        .env_remove("PABRICA_SESSION_TOKEN")
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(t) = token {
        c.env("PABRICA_SESSION_TOKEN", t);
    }
    pabrica_agents::contain::prepare_contained(&mut c);
    let agent = c.spawn().unwrap();
    let job = pabrica_agents::contain::contain(agent.id())
        .unwrap()
        .expect("a job on Windows");
    (agent.id(), job, agent)
}

#[test]
fn a_tokenless_call_from_an_orphan_in_an_agents_job_is_refused() {
    let engine = FakeEngine::start();
    let agents = AgentProcesses::shared();
    let sock = pipe();
    spawn_server(engine, &sock).unwrap();
    let ok = "PROBE ok=true code=";

    // The parent walk alone misses the orphan: registered by pid only, it passes as plain.
    let (pid, _job, agent) = orphan_under_a_job(&sock, None);
    agents.insert("ses_walk_only".into(), pid);
    pabrica_agents::contain::resume(pid).unwrap();
    assert_eq!(probe_says(agent), ok);
    agents.remove(&"ses_walk_only".into());

    // With the job registered, the server sees the orphan is under the agent.
    let (pid, job, agent) = orphan_under_a_job(&sock, None);
    agents.insert_in("ses_job".into(), pid, Some(job));
    pabrica_agents::contain::resume(pid).unwrap();
    assert_eq!(probe_says(agent), "PROBE ok=false code=Forbidden");
    agents.remove(&"ses_job".into());

    let (pid, job, agent) = orphan_under_a_job(&sock, Some("t"));
    agents.insert_in("ses_job_t".into(), pid, Some(job));
    pabrica_agents::contain::resume(pid).unwrap();
    assert_eq!(probe_says(agent), ok);
    agents.remove(&"ses_job_t".into());
}
