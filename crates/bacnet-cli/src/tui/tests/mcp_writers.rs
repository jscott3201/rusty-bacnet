//! One ledger entry per writer (#2988), with an agent attached: the agent
//! commands AO:1 at priority 8, the person here then commands it too, and
//! neither revert puts back what was there before the other's write. On
//! paused time, against the in-process lab.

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
use crate::tui::app::safety::Modal;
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
