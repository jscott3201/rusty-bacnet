//! An attached agent's batch confirms only what was shown (#3050): its
//! dialog pages under the agent's banner, and `y` hands the batch back to
//! the agent's session only once every page has been drawn. Here the
//! agent chooses what the dialog lists, so nothing it sends may be cut
//! off the screen. On paused time, against the in-process lab.

use bacnet_mcp::policy::MAX_WRITES;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use insta::assert_snapshot;
use ratatui::crossterm::event::KeyCode;
use serde_json::{Value, json};

use super::mcp_approve::{armed_site_with, asking, shown};
use super::mcp_attach::LAB;
use super::site::Server;
use super::writes::{modal, writes_sent};
use super::writes_confirm_pages::{long, page_through, refused};
use super::*;
use crate::tui::app::safety::{CONFIRM_GUARD, Modal};
use crate::tui::safety::{Change, Gate, Tier};

/// `bacnet_write` of [`long`]`(n)` to each AV:`n`'s Description, for `n`
/// from 1 to `count`, as one batch: request `id`.
fn batch(id: u64, count: u32) -> Value {
    let writes: Vec<Value> = (1..=count)
        .map(|n| {
            let value = format!("\"{}\"", long(n));
            json!({ "object": format!("av:{n}"), "property": "description", "value": value })
        })
        .collect();
    json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
        "name": "bacnet_write", "arguments": { "device": LAB, "writes": writes,
        "batch": true } } })
}

/// Acceptance: an agent's batch of twenty long Descriptions (bacnet-mcp's
/// most) at 80x24 pages under its banner, every item is listed in the
/// order its session sends them, and `y` hands nothing back until the
/// last page has been drawn. Then the batch goes, as one
/// WritePropertyMultiple, and each Description holds its value.
#[tokio::test(start_paused = true)]
async fn an_agents_batch_of_twenty_pages_and_y_waits_for_the_last() {
    let count = u32::try_from(MAX_WRITES).unwrap();
    assert_eq!(count, 20);
    let dir = tempfile::tempdir().unwrap();
    let server = Server {
        database: Some(super::lab::large_database(LAB, count)),
        ..Server::bare(100, LAB)
    };
    let mut site = armed_site_with(dir.path(), server).await;
    let mut call = asking(dir.path(), batch(2, count)).await;
    site.pump_until(|app| shown(app).is_some()).await;
    let Some(Modal::Confirm {
        change: Change::Write(preview),
        ..
    }) = modal(&site.app)
    else {
        panic!("{:?}", site.app.overlay);
    };
    assert_eq!(preview.gate, Gate::Allowed(Tier::T2));
    let objects: Vec<u32> = (preview.items.iter())
        .map(|i| i.spec.object.instance_number())
        .collect();
    assert_eq!(objects, (1..=count).collect::<Vec<u32>>(), "sent as asked");
    let first = screen(&mut site.app, 80, 24);
    assert_snapshot!("agent_batch_first_page_80x24", first);
    advance(&mut site.app, CONFIRM_GUARD);
    refused(&mut site.app, KeyCode::Char('y'), "the first page");
    let pinned = [
        "AGENT REQUEST from agent 1",
        "One WritePropertyMultiple of 20 write(s) to device 100",
        "T2: press y to send it | Esc cancels",
    ];
    let listed = page_through(&mut site.app, 24, &pinned, KeyCode::Char('y'));
    assert_eq!(listed, objects, "every item, in the order sent");
    assert!(shown(&site.app).is_some(), "still waiting");
    assert_eq!(writes_sent(&site), 0);
    site.press(KeyCode::Char('y')).await;
    let (_agent, answer) = site.pump_while(&mut call).await;
    assert_eq!(answer["result"]["isError"], json!(false), "{answer}");
    let result = &answer["result"]["structuredContent"];
    assert_eq!(result["approval"]["confirmed_via"], "tui");
    assert_eq!(writes_sent(&site), 1);
    let db = site.server(0).database().read().await;
    for n in 1..=count {
        let object = ObjectIdentifier::new(ObjectType::ANALOG_VALUE, n).unwrap();
        let value = (db.get(&object).unwrap())
            .read_property(PropertyIdentifier::DESCRIPTION, None)
            .unwrap();
        assert_eq!(value, PropertyValue::CharacterString(long(n)), "AV:{n}");
    }
    drop(db);
    site.stop().await;
}
