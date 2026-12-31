//! What the ledger can and can't record (#3332), on the in-memory site: a
//! one-shot write of a property above 4194303 goes, is recorded, read back
//! and restored by the TUI from the profile's ledger; and a write the
//! ledger couldn't record is refused by the one-shot `write` and by the
//! TUI before anyone is asked, with nothing sent, audited as not sent. On
//! paused time.

use std::path::Path;

use bacnet_tool::safety::Outcome;
use bacnet_tool::safety::ledger::{FILE, Ledger, MAX_ENTRIES, VERSION};
use bacnet_types::enums::{ObjectType, PropertyIdentifier as P};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use ratatui::crossterm::event::KeyCode;
use serde_json::{Value, json};

use super::cli_sc_cert::{PRIMARY_HUB, sc_database, sc_site};
use super::cli_writes::{one_shot, pv, records, refusal, request, site, wrote};
use super::site::{ClientLimits, Quirks, Server, Site};
use super::writes::{LAB, LAB_MAC, ao1, arm, audit, lab, modal, options, previewed, writes_sent};
use super::*;
use crate::commands::write::desk::Asked;
use crate::core::guard::Reason;
use crate::core::guard::tier_tests::Typed;
use crate::tui::app::safety::{CONFIRM_GUARD, Modal};
use crate::tui::profile::Safety;

fn object(kind: ObjectType, instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(kind, instance).unwrap()
}

/// `property` of `object` set to `value`, with no priority.
fn set(object: ObjectIdentifier, property: P, value: &str) -> Asked {
    Asked {
        object,
        property,
        index: None,
        value: value.into(),
        priority: None,
    }
}

/// What `site`'s device holds in `property` of `object`.
async fn held(site: &Site, object: ObjectIdentifier, property: P) -> PropertyValue {
    let db = site.server(0).database().read().await;
    db.get(&object)
        .unwrap()
        .read_property(property, None)
        .unwrap()
}

/// A ledger holding as many changes as it keeps, in `dir`.
fn fill(dir: &Path) {
    let entries: Vec<Value> = (1..=MAX_ENTRIES)
        .map(|id| {
            json!({
                "id": id, "run": "earlier", "at": "2026-12-06T00:00:00.000Z",
                "device": 7, "address": "10.0.0.7:47808",
                "object_type": ObjectType::ANALOG_VALUE.to_raw(), "instance": id,
                "property": P::PRESENT_VALUE.to_raw(),
                "priority": 12, "commandable": true, "before": null,
                "written": { "bytes": "4440A00000", "text": "5" },
                "state": "applied", "seq": id,
            })
        })
        .collect();
    let file = json!({ "version": VERSION, "entries": entries });
    std::fs::write(dir.join(FILE), file.to_string()).unwrap();
}

/// The primary hub's address of a BACnet/SC port (4194325) and a Color
/// Temperature object's default (4194331), each written at a terminal by
/// the one-shot `write`: sent, recorded with the old value and read back.
/// The TUI on the profile then lists both and puts the old values back.
#[tokio::test(start_paused = true)]
async fn properties_above_4194303_are_written_recorded_and_restored() {
    let port = object(ObjectType::NETWORK_PORT, 2);
    let lamp = object(ObjectType::COLOR_TEMPERATURE, 1);
    let text = |s: &str| PropertyValue::CharacterString(s.into());
    let new_hub = "wss://hub.example:4443";
    let cases = [
        (
            port,
            P::SC_PRIMARY_HUB_URI,
            format!("\"{new_hub}\""),
            text(new_hub),
            text(PRIMARY_HUB),
        ),
        (
            lamp,
            P::DEFAULT_COLOR_TEMPERATURE,
            "3000".into(),
            PropertyValue::Unsigned(3000),
            PropertyValue::Unsigned(4000),
        ),
    ];
    let dir = tempfile::tempdir().unwrap();
    let first = sc_site(false, Quirks::default()).await;
    let client = one_shot(&first).await;
    for ((object, property, value, written, _), answer) in cases.iter().zip(["100", "y"]) {
        assert!(property.to_raw() > 4_194_303);
        let mut tty = Typed::new(true, &[answer]);
        let write = request(vec![set(*object, *property, value)], None, false);
        let done = wrote(&client, dir.path(), false, write, &mut tty).await;
        assert_eq!(done.unwrap().sent[0].outcome, Outcome::Ack);
        assert_eq!(held(&first, *object, *property).await, *written);
    }
    client.stop().await.unwrap();
    first.stop().await;
    let ledger = Ledger::open(dir.path()).unwrap();
    let recorded: Vec<P> = ledger.entries().iter().map(|e| e.property()).collect();
    assert_eq!(recorded, cases.each_ref().map(|c| c.1));

    // The TUI opens the profile over a device holding what was written.
    let mut database = sc_database(false);
    for (object, property, _, written, _) in &cases {
        let object = database.get_mut(object).unwrap();
        object
            .write_property(*property, None, written.clone(), None)
            .unwrap();
    }
    let server = Server {
        database: Some(database),
        ..Server::lab(100, LAB)
    };
    let options = options(dir.path(), Safety::default(), false);
    let mut site = Site::start_with_options(vec![server], ClientLimits::default(), options).await;
    site.pump_until(|app| app.safety.policy.is_some()).await;
    assert_eq!(site.app.safety.ledger.len(), 2);
    arm(&mut site).await;
    site.press(KeyCode::Char('u')).await;
    site.press(KeyCode::Char('R')).await;
    advance(&mut site.app, CONFIRM_GUARD);
    // The port's address is T3, which takes the instance typed.
    type_text(&mut site.app, "100");
    site.press(KeyCode::Enter).await;
    site.pump_until(|app| app.safety.pending.is_none()).await;
    for (object, property, _, _, before) in &cases {
        assert_eq!(held(&site, *object, *property).await, *before);
    }
    assert!(Ledger::open(dir.path()).unwrap().entries().is_empty());
    site.stop().await;
}

/// At a terminal, where a person would be asked: a property that can't be
/// written, an array index no write takes and a full ledger are each
/// refused as `blocked`, saying why, with no prompt and no write sent, and
/// audited as the refusal at the save is.
#[tokio::test(start_paused = true)]
async fn a_one_shot_write_the_ledger_cannot_record_is_refused_unasked() {
    let ao = |property| set(ao1(), property, "\"x\"");
    let special = "its property is all, required or optional, which can't be written";
    let index = Asked {
        index: Some(u32::MAX),
        ..set(
            object(ObjectType::MULTI_STATE_VALUE, 1),
            P::STATE_TEXT,
            "\"x\"",
        )
    };
    let cases = [
        (ao(P::ALL), special, false),
        (ao(P::REQUIRED), special, false),
        (ao(P::OPTIONAL), special, false),
        (index, "its array index is 4294967295", false),
        (
            pv(ao1(), "42", Some(8)),
            "the ledger keeps at most 10000 changes: revert some first",
            true,
        ),
    ];
    let site = site().await;
    let client = one_shot(&site).await;
    for (asked, says, full) in cases {
        let dir = tempfile::tempdir().unwrap();
        if full {
            fill(dir.path());
        }
        let mut tty = Typed::new(true, &["y"]);
        let write = request(vec![asked], None, false);
        let refusal = refusal(wrote(&client, dir.path(), false, write, &mut tty).await);
        assert_eq!(refusal.reason, Reason::Blocked, "{says}");
        let message = &refusal.message;
        assert!(message.contains(says), "{message}");
        assert!(message.ends_with("; nothing was sent"), "{message}");
        assert!(tty.prompts.is_empty(), "{says}: asked {:?}", tty.prompts);
        assert_eq!(writes_sent(&site), 0, "{says}");
        let [unsent]: [Value; 1] = audit(dir.path()).try_into().unwrap();
        assert_eq!(unsent["event"], "write", "{unsent}");
        assert_eq!(unsent["outcome"]["result"], "not-sent", "{unsent}");
        let why = unsent["outcome"]["why"].as_str().unwrap();
        assert!(why.contains(says), "{unsent}");
        for field in ["target", "tier", "service", "front_end", "principal"] {
            assert!(!unsent[field].is_null(), "{field}: {unsent}");
        }
    }
    client.stop().await.unwrap();
    site.stop().await;
}

/// The TUI refuses such a write in place of its preview, sends nothing,
/// and audits it as not sent.
#[tokio::test(start_paused = true)]
async fn the_tui_refuses_what_the_ledger_cannot_record_before_the_preview() {
    let dir = tempfile::tempdir().unwrap();
    let mut site = lab(dir.path(), Safety::default(), Server::lab(100, LAB)).await;
    arm(&mut site).await;
    site.press(KeyCode::Char(':')).await;
    type_text(&mut site.app, "writem 100 ao:1 all \"x\"");
    site.press(KeyCode::Enter).await;
    previewed(&mut site).await;
    assert!(
        !matches!(modal(&site.app), Some(Modal::Confirm { .. })),
        "no preview to confirm"
    );
    let shown = screen(&mut site.app, 160, 40);
    assert!(shown.contains("can't be written"), "{shown}");
    assert_eq!(writes_sent(&site), 0);
    assert!(!site.hub.services_to(&LAB_MAC).is_empty(), "it was read");
    let [unsent]: [Value; 1] = records(dir.path(), "write").try_into().unwrap();
    assert_eq!(unsent["outcome"]["result"], "not-sent", "{unsent}");
    let why = unsent["outcome"]["why"].as_str().unwrap();
    assert!(why.contains("can't be written"), "{unsent}");
    for field in ["target", "tier", "service"] {
        assert!(!unsent[field].is_null(), "{field}: {unsent}");
    }
    assert!(Ledger::open(dir.path()).unwrap().entries().is_empty());
    site.stop().await;
}
