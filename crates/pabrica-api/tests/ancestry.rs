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
        .args(["--exact", "probe_child", "--nocapture", "--test-threads=1"])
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
}
