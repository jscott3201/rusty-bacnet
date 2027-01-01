//! An attached agent's write and revert of a File a BACnet/SC port names
//! (#3117), where the agent's server and this TUI each keep their own
//! memory of the device's ports (an attached agent's session keeps its own):
//! the agent's session read them before the port moved its operational
//! certificate to File 8, so it passes the change on, and the person here
//! confirms it. The TUI's desk reads the ports for itself,
//! finds File 8 named, and sends nothing for the agent, which isn't a
//! person, recording why. On paused time, against a device at revision 24.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use bacnet_tool::safety::certs::CERTIFICATE_FILE;
use bacnet_tool::safety::ledger::{FILE, VERSION};
use ratatui::crossterm::event::KeyCode;
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use super::mcp_approve::{armed_site_with, asking, shown};
use super::mcp_attach::{Agent, LAB};
use super::site::Site;
use super::writes::{audit, writes_sent};
use super::writes_cert_files::server;
use super::*;
use crate::tui::app::safety::CONFIRM_GUARD;

/// `bacnet_write` of File 8's File_Size, 0, as request `id`.
fn emptied(id: u64) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
        "name": "bacnet_write", "arguments": { "device": LAB, "writes": [
            { "object": "file:8", "property": "file-size", "value": 0 }] } } })
}

/// A ledger holding the agent's earlier write of File 8's File_Size, 0
/// over 27, as entry 1.
fn ledger() -> String {
    let entry = json!({
        "id": 1, "run": "4242-1763000000000", "at": "2026-11-13T10:00:00.000Z",
        "device": LAB, "address": "10.0.0.100:47808", "object_type": 10, "instance": 8,
        "property": 42, "index": null, "priority": null, "commandable": false,
        "before": { "bytes": "211b", "text": "27" },
        "written": { "bytes": "2100", "text": "0" },
        "state": "applied", "kept": false, "seq": 1,
        "front_end": "mcp", "principal": "tester",
    });
    json!({ "version": VERSION, "entries": [entry] }).to_string()
}

/// Confirm the T3 dialog on screen, typing the device instance once its
/// guard has passed.
async fn confirm_t3(site: &mut Site) {
    advance(&mut site.app, CONFIRM_GUARD);
    type_text(&mut site.app, "100");
    site.press(KeyCode::Enter).await;
}

/// Whether `answer` says, somewhere, that its change is for a person only
/// because a port keeps a certificate in the File.
fn for_a_person(answer: &Value) -> bool {
    let text = answer.to_string();
    text.contains("is for a person only") && text.contains(CERTIFICATE_FILE)
}

/// `agent`'s call `request`, waiting on a task of its own.
fn ask(mut agent: Agent, request: Value) -> JoinHandle<(Agent, Value)> {
    tokio::spawn(async move {
        let answer = agent.request(request).await;
        (agent, answer)
    })
}

#[tokio::test(start_paused = true)]
async fn the_tuis_desk_sends_nothing_for_an_agent_to_a_file_the_port_names() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(FILE), ledger()).unwrap();
    let operational = Arc::new(AtomicU32::new(5));
    let mut site = armed_site_with(dir.path(), server(&operational)).await;

    // The agent's session reads the ports: File 8 is no certificate's yet.
    let mut call = asking(dir.path(), emptied(2)).await;
    site.pump_until(|app| shown(app).is_some()).await;
    site.press(KeyCode::Esc).await;
    let (agent, declined) = site.pump_while(&mut call).await;
    let body = &declined["result"]["structuredContent"];
    assert_eq!(body["reason"], "declined", "{declined}");

    // The port moves its operational certificate to File 8; what that
    // session knows of it is stale, so the change reaches this TUI.
    operational.store(8, Ordering::Relaxed);
    let mut call = ask(agent, emptied(3));
    site.pump_until(|app| shown(app).is_some()).await;
    confirm_t3(&mut site).await;
    let (agent, answer) = site.pump_while(&mut call).await;
    assert!(for_a_person(&answer), "{answer}");
    assert_eq!(writes_sent(&site), 0, "nothing sent");
    let records = audit(dir.path());
    let refused = records
        .iter()
        .find(|r| r["event"] == "write" && r["outcome"]["result"] == "not-sent");
    assert!(refused.is_some_and(for_a_person), "{records:?}");

    // Its revert of the earlier write is a write to File 8 too.
    let revert = json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {
        "name": "bacnet_revert", "arguments": { "entries": [1] } } });
    let mut call = ask(agent, revert);
    site.pump_until(|app| shown(app).is_some_and(|who| who.contains("to revert")))
        .await;
    confirm_t3(&mut site).await;
    let (_agent, answer) = site.pump_while(&mut call).await;
    assert!(for_a_person(&answer), "{answer}");
    assert_eq!(writes_sent(&site), 0, "nothing sent");
    let ledger = crate::tui::safety::ledger::Ledger::open(dir.path()).unwrap();
    assert_eq!(ledger.entries().len(), 1, "the entry stays");
    let records = audit(dir.path());
    let reverted = records
        .iter()
        .find(|r| r["event"] == "revert" && r["outcome"]["result"] == "not-sent");
    assert!(reverted.is_some_and(for_a_person), "{records:?}");
    site.quit().await;
    site.stop().await;
}
