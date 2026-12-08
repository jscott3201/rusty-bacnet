//! A one-shot `write` on a profile `bacnet mcp serve` serves (#2979):
//! while the server runs, idle, the write is refused with status 4,
//! `workspace-locked`, before it builds the transport the server has up,
//! naming the server (#3038); the refusal is audited and nothing is
//! written. Once the server exits, the same write goes. And the server
//! and a TUI session take the profile in turn (#3038), the TUI's hold
//! taken here as its session takes it. The profile's port is 0, so no two
//! transports contend for one: without the marker each would start at
//! once.
#![cfg(all(feature = "tui", feature = "mcp"))]
#[allow(dead_code)]
mod support;

use std::io::{BufRead, BufReader, Write};
use std::net::Ipv4Addr;
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

use bacnet_server::server::BACnetServer;
use bacnet_tool::safety::FrontEnd;
use bacnet_tool::safety::lock::serving;
use bacnet_transport::bip::BipTransport;
use serde_json::{Value, json};
use support::lab::{lab_database, lab_identity};
use support::profile::{audit, run_in, store_text, workspace};

/// Profile `lab`: B/IP on loopback at any port, authorized for write
/// sessions at the TUI and for MCP, with the transport settings MCP's
/// authorization covered written as `bacnet mcp authorize` records them
/// (as in `scripts/release/mcpb/smoke-profile.toml`).
fn profile() -> String {
    let covered = r#"{"bip":{"bbmd":null,"broadcast":"255.255.255.255","interface":"127.0.0.1","min_interval_ms":0,"port":0,"renewal_secs":null,"timeout_ms":6000,"ttl":300},"mstp":null,"sc":null,"transport":"bip"}"#;
    let safety = "writes = \"session\"\ndangerous = false\n";
    format!(
        "version = 1\ntransport = \"bip\"\nauthorized_at_unix = 1\n\n[bip]\ninterface = \
         \"127.0.0.1\"\nport = 0\nbroadcast = \"255.255.255.255\"\ntimeout_ms = \
         6000\nmin_interval_ms = 0\nttl = 300\n\n[safety]\n{safety}\n[authorized_safety]\n\
         {safety}\n[mcp]\nnetworks = [0]\nauthorized_at_unix = 1793577600\n\
         authorized_transport = '{covered}'\n\n[mcp.authorized]\nnetworks = [0]\n"
    )
}

/// The lab device on loopback, and its address as a target.
async fn lab() -> (BACnetServer<BipTransport>, String) {
    let server = BACnetServer::bip_builder()
        .interface(Ipv4Addr::LOCALHOST)
        .port(0)
        .device(lab_identity(1234))
        .database(lab_database(1234))
        .build()
        .await
        .unwrap();
    let mac = server.local_mac();
    let target = format!("127.0.0.1:{}", u16::from_be_bytes([mac[4], mac[5]]));
    (server, target)
}

/// The server's command line, on profile `lab`.
const SERVE: [&str; 5] = ["mcp", "serve", "--stdio", "--profile", "lab"];

/// What a refusal names for the profile's serving marker held by `named`
/// (`bacnet tui`) as process `pid`: Windows can't read a locked file, so
/// there the holder goes unnamed (`bacnet_tool::safety::lock`).
fn served_by(named: &str, pid: u32) -> String {
    if cfg!(windows) {
        "served by another bacnet process".into()
    } else {
        format!("served by {named} (pid {pid})")
    }
}

/// `bacnet mcp serve --stdio --profile lab`, started and answering, then
/// idle: no call is sent. Killed if the test ends without stopping it.
struct Served {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    log: std::path::PathBuf,
}

impl Served {
    /// Start the server on the profiles in `config` and wait for its
    /// answer to `initialize`, which comes once it is serving.
    fn start(config: &Path) -> Self {
        let log = config.join("mcp-stderr.log");
        let mut child = support::command()
            .env("BACNET_CONFIG_DIR", config)
            .args(SERVE)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut served = Self {
            child,
            stdin,
            stdout,
            log,
        };
        let initialize = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": { "name": "test-host", "version": "1" } } });
        let stdin = served.stdin.as_mut().unwrap();
        writeln!(stdin, "{initialize}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        let read = served.stdout.read_line(&mut line).unwrap();
        let answer: Value = serde_json::from_str(line.trim_end())
            .unwrap_or_else(|e| panic!("no answer ({read} bytes, {e}): {}", served.stderr()));
        assert_eq!(answer["id"], 1, "{answer}");
        assert!(answer.get("result").is_some(), "{answer}");
        served
    }

    fn stderr(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// Close stdin, as an agent host does, and wait for a clean exit.
    fn stop(mut self) {
        drop(self.stdin.take());
        let status = self.child.wait().unwrap();
        assert!(status.success(), "{status}: {}", self.stderr());
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// While an idle server serves the profile, a T1 write is refused before
/// its transport (status 4, `workspace-locked`, naming the server), the
/// refusal audited as the CLI's and nothing written; after the server
/// exits it goes.
#[tokio::test]
async fn a_write_waits_for_mcp_serve_on_the_profile_to_end() {
    let (mut device, target) = lab().await;
    let config = store_text(&profile());
    let write = [
        "--json",
        "--allow-write",
        "write",
        &target,
        "ao:1",
        "pv",
        "42@12",
        "--profile",
        "lab",
    ];
    let server = Served::start(config.path());
    let output = run_in(config.path(), write).await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(4), "{stderr}");
    assert!(output.stdout.is_empty());
    let refused: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(refused["reason"], "workspace-locked", "{refused}");
    let message = refused["message"].as_str().unwrap();
    let named = served_by("bacnet mcp serve", server.child.id());
    assert!(message.contains(&named), "{message}");
    let ledger = workspace(config.path()).join("ledger.json");
    assert!(!ledger.exists(), "nothing written");
    let records = audit(config.path());
    let [record] = <[_; 1]>::try_from(records).unwrap();
    assert_eq!(record["front_end"], "cli", "{record}");
    assert_eq!(record["outcome"]["why"]["reason"], "workspace-locked");

    server.stop();
    let output = run_in(config.path(), write).await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let sent: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(sent["tier"], "T1", "{sent}");
    assert_eq!(sent["results"][0]["applied"], true, "{sent}");
    assert!(ledger.exists());
    device.stop().await.unwrap();
}

/// One front end serves a profile at a time (#3038). While a TUI session
/// holds the profile (its call, made here), `bacnet mcp serve` on it
/// doesn't start: it exits with status 1 and names the TUI, before its
/// transport is built. Once the TUI has let go the server starts, and then
/// the TUI's call is refused, naming the server and its process id; after
/// the server exits it is taken.
#[tokio::test]
async fn mcp_serve_and_a_tui_session_take_the_profile_in_turn() {
    let config = store_text(&profile());
    let dir = workspace(config.path());
    std::fs::create_dir_all(&dir).unwrap();
    let tui = serving(&dir, &FrontEnd::Tui).unwrap();
    let output = run_in(config.path(), SERVE).await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(output.stdout.is_empty());
    let named = served_by("bacnet tui", std::process::id());
    assert!(stderr.contains(&named), "{stderr}");
    drop(tui);

    let server = Served::start(config.path());
    let refused = serving(&dir, &FrontEnd::Tui).unwrap_err();
    let named = served_by("bacnet mcp serve", server.child.id());
    assert!(refused.contains(&named), "{refused}");
    server.stop();
    serving(&dir, &FrontEnd::Tui).unwrap();
}
