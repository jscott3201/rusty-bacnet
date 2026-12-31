//! A ledger file the session can't trust (#2985), on the lab site: values
//! show as their bytes; a refused file opens the ledger view, which says
//! why, naming the file; the status bar says so; arming, a write and a
//! revert are refused with nothing sent; an agent attached here reverts
//! nothing either; and the file is left byte for byte. On paused time.

use std::path::Path;

use ratatui::crossterm::event::KeyCode;

use super::site::{ClientLimits, Server, Site};
use super::writes::*;
use super::writes_ledger::{earlier, leave_ledger};
use super::*;
use crate::tui::app::safety::Modal;
use crate::tui::profile::Safety;
use crate::tui::safety::ledger::{Entry, Origin, State};
use crate::tui::safety::{Change, Gate, Preview, SafetyCommand, SafetyEvent, Stored, Tier};
use bacnet_tool::safety::FrontEnd;

/// The lab site on a ledger an earlier run left with `entries`, its
/// ledger view open.
async fn opened(dir: &Path, entries: &[Entry]) -> Site {
    leave_ledger(dir, entries);
    let options = options(dir, Safety::default(), false);
    let mut site = Site::start_with_options(
        vec![Server::lab(100, LAB)],
        ClientLimits::default(),
        options,
    )
    .await;
    site.pump_until(|app| app.safety.policy.is_some()).await;
    assert!(matches!(modal(&site.app), Some(Modal::Ledger { .. })));
    site
}

/// A T1 change of one's own, at priority 12, that the file says wrote
/// SPOOF over EVIL where its bytes write 42 over 7.
fn spoofed() -> Entry {
    Entry {
        priority: Some(12),
        written: Stored {
            bytes: vec![0x44, 0x42, 0x28, 0x00, 0x00],
            text: "SPOOF".into(),
        },
        before: Some(Stored {
            bytes: vec![0x44, 0x40, 0xE0, 0x00, 0x00],
            text: "EVIL".into(),
        }),
        ..earlier(State::Applied)
    }
}

/// A value shows as its bytes, whatever text the file gives it: the
/// spoofed change shows 42 over 7 in the ledger. What else the file
/// gives is cleaned and cut short: an agent's principal and a front end's
/// name (quoted, #2988), and a string value holding an escape and a
/// direction override.
#[tokio::test(start_paused = true)]
async fn a_value_shows_as_its_bytes_in_the_ledger() {
    let dir = tempfile::tempdir().unwrap();
    let agents = Entry {
        id: 2,
        seq: 2,
        priority: Some(13),
        origin: Origin::mcp("p".repeat(100)),
        ..earlier(State::Applied)
    };
    // Description: CharacterStrings of an escape, U+202E and 100 Qs
    // written over 100 Js.
    let string = |letter: u8| {
        let mut bytes = vec![0x75, 105, 0x00, 0x1B, 0xE2, 0x80, 0xAE];
        bytes.extend([letter; 100]);
        Stored {
            bytes,
            text: String::new(),
        }
    };
    let string = Entry {
        id: 3,
        seq: 3,
        priority: None,
        commandable: false,
        property: 28,
        written: string(b'Q'),
        before: Some(string(b'J')),
        ..earlier(State::Applied)
    };
    let other = Entry {
        id: 4,
        seq: 4,
        priority: Some(14),
        origin: Origin {
            front_end: FrontEnd::Other("Z".repeat(100)),
            principal: None,
        },
        ..earlier(State::Applied)
    };
    let entries = [spoofed(), agents, string, other];
    let mut site = opened(dir.path(), &entries).await;
    let shown = screen(&mut site.app, 120, 40);
    let count = |c: char| shown.chars().filter(|&s| s == c).count();
    // The escape and the override show by their codes (#2993), which the
    // cut to 80 characters counts.
    assert!((60..=80).contains(&count('Q')), "{shown}");
    assert!((60..=80).contains(&count('J')), "{shown}");
    // A writer's name is cut to 40 characters and quoted (#2988).
    assert_eq!(
        count('Z'),
        bacnet_tool::safety::ledger::WHO_CHARS,
        "{shown}"
    );
    assert!(
        shown.contains(&format!("[\"{}\"…]", "Z".repeat(40))),
        "{shown}"
    );
    assert!(!shown.contains(['\u{1b}', '\u{202e}']), "{shown}");
    assert!(shown.contains(r#""\u{1b}\u{202e}QQQ"#), "{shown}");
    assert!(shown.contains("@12: 42 (undo: 7)"), "{shown}");
    assert!(
        !shown.contains("SPOOF") && !shown.contains("EVIL"),
        "{shown}"
    );
    // The agent's mark wraps after `[mcp:`.
    assert!(shown.contains("[earlier run] [mcp: "), "{shown}");
    let agents = format!("\"{}\"…]", "p".repeat(40));
    assert!(shown.contains(&agents), "{shown}");
    site.stop().await;
}

/// The reverts `R` offers for the spoofed change show 42 going back to 7:
/// unarmed, the ledger's own question for one's own T1 change, which one
/// `y` answers; armed, the confirmation dialog for an agent's.
#[tokio::test(start_paused = true)]
async fn a_value_shows_as_its_bytes_in_the_revert_dialog() {
    let dir = tempfile::tempdir().unwrap();
    let mut site = opened(dir.path(), &[spoofed()]).await;
    site.press(KeyCode::Char('R')).await;
    let shown = screen(&mut site.app, 120, 40);
    assert!(shown.contains("Revert 1 change(s)"), "{shown}");
    assert!(shown.contains("@12 [earlier run]"), "{shown}");
    assert!(shown.contains("  before: 42 "), "{shown}");
    assert!(shown.contains("  after:  7 "), "{shown}");
    assert!(
        !shown.contains("SPOOF") && !shown.contains("EVIL"),
        "{shown}"
    );
    site.press(KeyCode::Esc).await;
    assert_eq!(writes_sent(&site), 0);
    site.stop().await;

    let dir = tempfile::tempdir().unwrap();
    let agents = Entry {
        origin: Origin::mcp("agent"),
        ..spoofed()
    };
    let mut site = opened(dir.path(), &[agents]).await;
    site.press(KeyCode::Esc).await;
    arm(&mut site).await;
    site.press(KeyCode::Char('u')).await;
    site.press(KeyCode::Char('R')).await;
    assert!(
        matches!(
            modal(&site.app),
            Some(Modal::Confirm {
                change: Change::Revert(_),
                ..
            })
        ),
        "{:?}",
        modal(&site.app)
    );
    let shown = screen(&mut site.app, 120, 40);
    assert!(shown.contains("@12 [mcp: \"agent\"]"), "{shown}");
    assert!(shown.contains("  before: 42 "), "{shown}");
    assert!(shown.contains("  after:  7 "), "{shown}");
    assert!(
        !shown.contains("SPOOF") && !shown.contains("EVIL"),
        "{shown}"
    );
    site.press(KeyCode::Esc).await;
    assert_eq!(writes_sent(&site), 0);
    site.stop().await;
}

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
    assert_eq!(refused.path, path);
    let why = "refused: entry 1: its priority is outside 1 to 16";
    assert_eq!(refused.why, why);
    assert!(site.app.safety.ledger.is_empty());
    assert!(matches!(modal(&site.app), Some(Modal::Ledger { .. })));
    // The reason is a line of its own, whatever the temporary path's
    // length (a_refused_ledger_shows_its_reason_whatever_the_path).
    let shown = screen(&mut site.app, 120, 40);
    assert!(shown.contains(&format!("Ledger {why}")), "{shown}");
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
            reverts: false,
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
