//! Each writer's own ledger entries (#2988), with an agent attached: the
//! agent commands AO:1 at priority 8, the person here then commands it
//! too, and neither revert puts back what was there before the other's
//! write; a write after the other writer's is an entry of its own, so
//! reverting all newest first unwinds to what was there. On paused time,
//! against the in-process lab.

use bacnet_tool::safety::desk::{CHANGED, OVERTAKEN};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use ratatui::crossterm::event::KeyCode;
use serde_json::json;

use super::browser::{open_device, open_object};
use super::mcp_approve::{armed_site, asking, shown};
use super::mcp_approve_revert::{confirm_t2, revert, written};
use super::site::Site;
use super::writes::{LAB, ao1, finished, modal, slot, writes_sent};
use crate::tui::app::safety::{CONFIRM_GUARD, Modal};
use crate::tui::safety::Stored;
use crate::tui::safety::ledger::Origin;

/// The agent's 42 at priority 8 (entry 1), then the person's 60 there
/// (entry 2), each confirmed here; the browser left on AO:1.
async fn both_wrote(site: &mut Site, dir: &std::path::Path) {
    written(site, dir, 42, 8).await;
    open_device(site).await;
    open_object(site, "analog-output").await;
    super::writes::write(site, "60", "8").await;
    site.press(KeyCode::Char('y')).await;
    finished(site).await;
    site.press(KeyCode::Esc).await;
    let ledger = &site.app.safety.ledger;
    let origins: Vec<(u64, &Origin)> = ledger.iter().map(|e| (e.id, &e.origin)).collect();
    // The listener's principal (`mcp_attach::plan`).
    let agent = Origin::mcp("tester");
    assert_eq!(origins, [(1, &agent), (2, &Origin::tui())]);
    assert_eq!(slot(site, 8).await, PropertyValue::Real(60.0));
}

/// The issue's case: the agent's revert of its 42, confirmed here, is
/// left with nothing sent, naming the person whose 60 came after it; the
/// slot keeps the 60 and both entries stay.
#[tokio::test(start_paused = true)]
async fn an_agents_revert_waits_for_the_persons_later_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut site = armed_site(dir.path()).await;
    both_wrote(&mut site, dir.path()).await;
    let before = writes_sent(&site);
    let mut undo = asking(dir.path(), revert(5, &[1])).await;
    site.pump_until(|app| shown(app).is_some_and(|who| who.contains("to revert")))
        .await;
    confirm_t2(&mut site).await;
    let (_agent, answer) = site.pump_while(&mut undo).await;
    let result = &answer["result"]["structuredContent"]["results"][0];
    assert_eq!(result["applied"], json!(false), "{answer}");
    let why = result["outcome"]["why"].as_str().unwrap();
    assert!(why.starts_with(OVERTAKEN), "{why}");
    assert!(
        why.contains("the person at the TUI wrote this target"),
        "{why}"
    );
    assert_eq!(writes_sent(&site), before, "nothing sent");
    assert_eq!(
        slot(&site, 8).await,
        PropertyValue::Real(60.0),
        "the person's"
    );
    assert_eq!(site.app.safety.ledger.len(), 2, "both stay");
    site.quit().await;
    site.stop().await;
}

/// Reverting all here, newest first, after an operator took slot 8 from
/// the person: the person's entry is left as changed since, so the
/// agent's under it waits, and nothing is sent for either. The ledger
/// says why for each entry on a line of its own, naming the person for
/// the agent's.
#[tokio::test(start_paused = true)]
async fn revert_all_says_why_each_entry_is_left() {
    let dir = tempfile::tempdir().unwrap();
    let mut site = armed_site(dir.path()).await;
    both_wrote(&mut site, dir.path()).await;
    {
        let operator = bacnet_objects::command_source::CommandOrigin::Local {
            owner_device: ObjectIdentifier::new(ObjectType::DEVICE, LAB).unwrap(),
            initiating_object: None,
        };
        let mut db = site.server(0).database().write().await;
        let object = db.get_mut(&ao1()).unwrap();
        let theirs = PropertyValue::Real(50.0);
        let pv = PropertyIdentifier::PRESENT_VALUE;
        object
            .write_property_from(pv, None, theirs, Some(8), &operator)
            .unwrap();
    }
    let before = writes_sent(&site);
    site.press(KeyCode::Char('u')).await;
    site.press(KeyCode::Char('R')).await;
    confirm_t2(&mut site).await;
    site.pump_until(|app| {
        matches!(
            modal(app),
            Some(Modal::Ledger {
                notice: Some(_),
                ..
            })
        )
    })
    .await;
    let Some(Modal::Ledger {
        notice: Some(notice),
        ..
    }) = modal(&site.app)
    else {
        unreachable!();
    };
    let lines: Vec<&str> = notice.split('\n').collect();
    let [head, person, agent] = lines.as_slice() else {
        panic!("{notice}");
    };
    assert_eq!(*head, "Reverted; 2 change(s) left.");
    assert!(person.ends_with(CHANGED), "{person}");
    assert!(agent.contains(OVERTAKEN), "{agent}");
    assert!(
        agent.contains("the person at the TUI wrote this target"),
        "{agent}"
    );
    // On screen, each on a row of its own.
    let text = super::screen(&mut site.app, 120, 40);
    let rows: Vec<&str> = text.lines().collect();
    let head = rows
        .iter()
        .position(|row| row.contains("│ Reverted; 2 change(s) left. "));
    let head = head.unwrap_or_else(|| panic!("{text}"));
    let first = "│ device 100 analog-output 1 present-value @8: not sent: ";
    assert!(rows[head + 1].contains(first), "{text}");
    assert_eq!(writes_sent(&site), before, "nothing sent");
    assert_eq!(
        slot(&site, 8).await,
        PropertyValue::Real(50.0),
        "the operator's"
    );
    site.quit().await;
    site.stop().await;
}

/// `R` here, the device's dialog confirmed once its guard has passed
/// (Enter at T1, else `y`), and the ledger's report once the revert ends.
async fn revert_all_here(site: &mut Site, t1: bool) -> String {
    site.press(KeyCode::Char('u')).await;
    site.press(KeyCode::Char('R')).await;
    super::advance(&mut site.app, CONFIRM_GUARD);
    super::screen(&mut site.app, 120, 40);
    let key = if t1 {
        KeyCode::Enter
    } else {
        KeyCode::Char('y')
    };
    site.press(key).await;
    site.pump_until(|app| {
        matches!(
            modal(app),
            Some(Modal::Ledger {
                notice: Some(_),
                ..
            })
        )
    })
    .await;
    match modal(&site.app) {
        Some(Modal::Ledger {
            notice: Some(notice),
            ..
        }) => notice.clone(),
        _ => unreachable!(),
    }
}

/// The review's case (#2988): after the person's 60 over the agent's 42,
/// the agent's 50 at slot 8 is an entry of its own over the 60, not a
/// change to its first entry. Reverting all here, newest first, then
/// unwinds each in turn to the empty slot, and the ledger is empty.
#[tokio::test(start_paused = true)]
async fn an_agents_write_after_the_persons_is_an_entry_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let mut site = armed_site(dir.path()).await;
    both_wrote(&mut site, dir.path()).await;
    written(&mut site, dir.path(), 50, 8).await;
    site.pump_until(|app| app.safety.ledger.len() == 3).await;
    let ledger = &site.app.safety.ledger;
    let agent = Origin::mcp("tester");
    let origins: Vec<(u64, &Origin)> = ledger.iter().map(|e| (e.id, &e.origin)).collect();
    assert_eq!(origins, [(1, &agent), (2, &Origin::tui()), (3, &agent)]);
    let under = ledger[2].before.as_ref().map(|b| b.text.as_str());
    assert_eq!(under, Some("60"), "over the person's");
    let notice = revert_all_here(&mut site, false).await;
    assert_eq!(notice, "Reverted; 0 change(s) left.");
    assert!(site.app.safety.ledger.is_empty());
    assert_eq!(slot(&site, 8).await, PropertyValue::Null, "as it was");
    site.quit().await;
    site.stop().await;
}

/// MSV:1's State_Text, or an element of it, as the device encodes it.
fn texts(texts: &[&str]) -> Stored {
    let mut buf = bytes::BytesMut::new();
    for text in texts {
        let value = PropertyValue::CharacterString((*text).into());
        bacnet_encoding::primitives::encode_property_value(&mut buf, &value).unwrap();
    }
    Stored {
        bytes: buf.to_vec(),
        text: format!("{texts:?}"),
    }
}

/// MSV:1's State_Text on the lab device.
async fn state_texts(site: &Site) -> PropertyValue {
    let db = site.server(0).database().read().await;
    let msv = ObjectIdentifier::new(ObjectType::MULTI_STATE_VALUE, 1).unwrap();
    let object = db.get(&msv).unwrap();
    object
        .read_property(PropertyIdentifier::STATE_TEXT, None)
        .unwrap()
}

/// The texts as a State_Text value.
fn list(texts: &[&str]) -> PropertyValue {
    let texts = texts
        .iter()
        .map(|t| PropertyValue::CharacterString((*t).into()));
    PropertyValue::List(texts.collect())
}

/// The covered case (#2988): the person's whole State_Text, left by an
/// earlier run, then the agent's `[1]` over it, then the person's `[2]`.
/// The person's whole entry covers `[2]`, but the agent's came between,
/// so the person's write is an entry of its own (before: their own `W2`).
/// Reverting all here, newest first, puts back `[2]`, then the agent's
/// `[1]`, then the array as it was before any of them.
#[tokio::test(start_paused = true)]
async fn an_element_write_after_the_agents_is_an_entry_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let original = ["State 1", "State 2", "State 3"];
    let whole = ["W1", "W2", "W3"];
    let earlier = crate::tui::safety::ledger::Entry {
        id: 1,
        run: "earlier-run".into(),
        at: "2026-12-06T12:00:00.000Z".into(),
        device: LAB,
        address: Some(bacnet_ops::DeviceAddress::local(&super::writes::LAB_MAC).unwrap()),
        object_type: ObjectType::MULTI_STATE_VALUE.to_raw(),
        instance: 1,
        property: PropertyIdentifier::STATE_TEXT.to_raw(),
        index: None,
        priority: None,
        commandable: false,
        before: Some(texts(&original)),
        written: texts(&whole),
        state: crate::tui::safety::ledger::State::Applied,
        kept: false,
        seq: 1,
        origin: Origin::tui(),
    };
    let file = json!({ "version": crate::tui::safety::ledger::VERSION, "entries": [earlier] });
    std::fs::write(dir.path().join("ledger.json"), file.to_string()).unwrap();
    let mut site = armed_site(dir.path()).await;
    {
        let mut db = site.server(0).database().write().await;
        let msv = ObjectIdentifier::new(ObjectType::MULTI_STATE_VALUE, 1).unwrap();
        let object = db.get_mut(&msv).unwrap();
        let texts = PropertyIdentifier::STATE_TEXT;
        object
            .write_property(texts, None, list(&whole), None)
            .unwrap();
    }
    let agents = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
        "name": "bacnet_write", "arguments": { "device": LAB, "writes": [{
            "object": "msv:1", "property": "state-text[1]", "value": "\"P\"" }] } } });
    let mut call = asking(dir.path(), agents).await;
    site.pump_until(|app| shown(app).is_some()).await;
    super::screen(&mut site.app, 120, 40);
    super::advance(&mut site.app, CONFIRM_GUARD);
    site.press(KeyCode::Enter).await;
    let (_agent, answer) = site.pump_while(&mut call).await;
    assert_eq!(answer["result"]["isError"], json!(false), "{answer}");

    site.press(KeyCode::Char(':')).await;
    super::type_text(&mut site.app, "writem 100 msv:1 state-text[2] \"Q\"");
    site.press(KeyCode::Enter).await;
    super::writes::previewed(&mut site).await;
    site.press(KeyCode::Char('y')).await;
    finished(&mut site).await;
    site.press(KeyCode::Esc).await;
    assert_eq!(state_texts(&site).await, list(&["P", "Q", "W3"]));
    let ledger = &site.app.safety.ledger;
    let entries: Vec<(u64, &Origin, Option<u32>)> =
        ledger.iter().map(|e| (e.id, &e.origin, e.index)).collect();
    let (person, agent) = (Origin::tui(), Origin::mcp("tester"));
    let expected = [
        (1, &person, None),
        (2, &agent, Some(1)),
        (3, &person, Some(2)),
    ];
    assert_eq!(entries, expected, "an entry of its own");
    let under = ledger[2].before.as_ref().map(|b| &b.bytes);
    assert_eq!(
        under,
        Some(&texts(&["W2"]).bytes),
        "over the person's own W2"
    );

    let notice = revert_all_here(&mut site, true).await;
    assert_eq!(notice, "Reverted; 0 change(s) left.");
    assert!(site.app.safety.ledger.is_empty());
    assert_eq!(state_texts(&site).await, list(&original), "as it was");
    site.quit().await;
    site.stop().await;
}
