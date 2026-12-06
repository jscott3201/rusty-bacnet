//! A ledger file the session can't trust (#2985), on the lab site: the
//! ledger view opens and says why, naming the file; the status bar says
//! so; arming, a write and a revert are refused with nothing sent; an
//! agent attached here reverts nothing either; and the file is left byte
//! for byte. On paused time.

use std::path::Path;

use ratatui::crossterm::event::KeyCode;

use super::site::{ClientLimits, Server, Site};
use super::writes::*;
use super::writes_ledger::{earlier, leave_ledger};
use super::*;
use crate::tui::app::safety::Modal;
use crate::tui::profile::Safety;
use crate::tui::safety::ledger::{Entry, State};
use crate::tui::safety::{Gate, Preview, SafetyCommand, SafetyEvent, Tier};

/// A ledger an earlier run left, its one entry at priority 17, which no
/// write could have recorded; the file's bytes.
fn spoiled(dir: &Path) -> Vec<u8> {
    let entry = Entry {
        priority: Some(17),
        ..earlier(State::Applied)
    };
    leave_ledger(dir, &[entry]);
    std::fs::read(dir.join("ledger.json")).unwrap()
}

/// The reason the worker refuses `command` with.
async fn refusal(site: &mut Site, command: SafetyCommand) -> String {
    site.send(vec![Command::Safety(command)]).await;
    let mut why = String::new();
    site.pump_events_until(|event| match event {
        WorkerEvent::Safety(SafetyEvent::Refused { reason, .. }) => {
            why = reason.clone();
            true
        }
        _ => false,
    })
    .await;
    why
}

/// A session on a refused ledger: the ledger view opens on it, naming the
/// file and why, the status bar says `ledger refused`, and arming, a
/// preview, a write and a revert are each refused, naming the file, with
/// nothing sent. The file is as it was when the session ends.
#[tokio::test(start_paused = true)]
async fn a_refused_ledger_is_shown_and_nothing_is_written_or_reverted() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = spoiled(dir.path());
    let path = dir.path().join("ledger.json").display().to_string();
    let options = options(dir.path(), Safety::default(), false);
    let mut site = Site::start_with_options(
        vec![Server::lab(100, LAB)],
        ClientLimits::default(),
        options,
    )
    .await;
    site.pump_until(|app| app.safety.policy.is_some()).await;
    let refused = site.app.safety.refused.clone().expect("refused");
    assert!(refused.contains(&path), "{refused}");
    assert!(refused.contains("priority is outside 1 to 16"), "{refused}");
    assert!(site.app.safety.ledger.is_empty());
    assert!(matches!(modal(&site.app), Some(Modal::Ledger { .. })));
    let shown = screen(&mut site.app, 120, 40);
    assert!(shown.contains("priority is outside 1 to 16"), "{shown}");
    assert!(shown.contains("ledger refused"), "{shown}");

    let arm = SafetyCommand::Arm {
        reason: String::new(),
        minutes: 15,
    };
    let why = refusal(&mut site, arm).await;
    assert!(why.contains(&path), "{why}");
    assert!(site.app.safety.armed.is_none());
    let entry = Entry {
        priority: Some(12),
        ..earlier(State::Applied)
    };
    let revert = SafetyCommand::Revert {
        req: 9,
        entries: vec![entry],
    };
    let why = refusal(&mut site, revert).await;
    assert!(why.contains(&path), "{why}");
    let prepare = SafetyCommand::Prepare {
        req: 10,
        specs: vec![spec(Some("1"), 12)],
        batch: false,
        named: None,
    };
    let why = refusal(&mut site, prepare).await;
    assert!(why.contains(&path), "{why}");
    let execute = SafetyCommand::Execute {
        req: 11,
        preview: Box::new(Preview {
            address: spec(None, 12).address,
            device: LAB,
            items: Vec::new(),
            batch: false,
            gate: Gate::Allowed(Tier::T1),
            why: None,
        }),
    };
    let why = refusal(&mut site, execute).await;
    assert!(why.contains(&path), "{why}");
    assert_eq!(writes_sent(&site), 0);
    site.stop().await;
    assert_eq!(
        std::fs::read(dir.path().join("ledger.json")).unwrap(),
        bytes
    );
}

/// An agent attached to a session whose ledger is refused asks to revert
/// all its changes: refused as the ledger's fault, naming the file, with
/// nothing sent and the file left as it is.
#[cfg(feature = "mcp")]
#[tokio::test(start_paused = true)]
async fn an_attached_revert_against_a_refused_ledger_sends_nothing() {
    use bacnet_mcp::policy::{WriteMode, WritePolicy};
    use serde_json::json;

    use super::mcp_approve::asking;
    use super::mcp_attach::{mcp_agents, plan};
    use crate::tui::worker::session::SessionOptions;

    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let bytes = spoiled(dir.path());
    let mut listening = plan(dir.path());
    listening.policy.writes = WritePolicy {
        mode: WriteMode::Elicit,
        workspace: Some(listening.workspace.clone()),
        ..WritePolicy::default()
    };
    let options = SessionOptions {
        attach: Some(listening),
        ..options(dir.path(), Safety::default(), false)
    };
    let servers = vec![Server::lab(100, LAB)];
    let mut site = Site::start_with_options(servers, ClientLimits::default(), options).await;
    site.pump_until(|app| app.safety.policy.is_some()).await;
    assert!(matches!(modal(&site.app), Some(Modal::Ledger { .. })));
    site.press(KeyCode::Esc).await;
    site.who_is("", 1).await;
    site.pump_until(|app| mcp_agents(app) == Some(0)).await;

    let request = json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
        "name": "bacnet_revert", "arguments": { "all": true } } });
    let mut call = asking(dir.path(), request).await;
    let (_agent, answer) = site.pump_while(&mut call).await;
    let body = &answer["result"]["structuredContent"];
    assert_eq!(body["reason"], json!("ledger-refused"), "{answer}");
    let path = dir.path().join("ledger.json").display().to_string();
    assert!(body["message"].as_str().unwrap().contains(&path), "{body}");
    assert_eq!(writes_sent(&site), 0);
    site.stop().await;
    assert_eq!(
        std::fs::read(dir.path().join("ledger.json")).unwrap(),
        bytes
    );
}
