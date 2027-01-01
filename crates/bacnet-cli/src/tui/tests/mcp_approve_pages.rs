//! An attached agent's request confirms only what was shown (#3050): its
//! dialog pages under the agent's banner, lists every write in the order
//! its session sends them (a revert's newest first, a WriteProperty each),
//! and hands the request back only once every page has been drawn. Here
//! the agent chooses what the dialog lists, so nothing it sends may be cut
//! off the screen or listed out of order. On paused time, against the
//! in-process lab.

use bacnet_mcp::policy::MAX_WRITES;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use insta::assert_snapshot;
use ratatui::crossterm::event::KeyCode;
use serde_json::{Value, json};

use super::mcp_approve::{armed_site_with, asking, events, shown};
use super::mcp_approve_revert::revert;
use super::mcp_attach::{LAB, attached_as};
use super::site::{Server, Site};
use super::writes::{audit, modal, writes_sent};
use super::writes_confirm_pages::{long, page_through, refused};
use super::*;
use crate::tui::app::safety::{CONFIRM_GUARD, Modal};
use crate::tui::safety::{Change, Gate, Preview, Tier};

/// The lab as `count` analog values.
fn points(count: u32) -> Server {
    Server {
        database: Some(super::lab::large_database(LAB, count)),
        ..Server::bare(100, LAB)
    }
}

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

/// `bacnet_write` of `text` to AV:`n`'s Description alone, as request `id`.
fn described(id: u64, n: u32, text: &str) -> Value {
    let write = json!({ "object": format!("av:{n}"), "property": "description",
        "value": format!("\"{text}\"") });
    json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
        "name": "bacnet_write", "arguments": { "device": LAB, "writes": [write] } } })
}

/// The preview the dialog on screen shows.
fn previewed(app: &App) -> &Preview {
    match modal(app) {
        Some(Modal::Confirm {
            change: Change::Write(preview),
            ..
        }) => preview,
        other => panic!("expected an agent's preview, got {other:?}"),
    }
}

/// The instances a preview writes, in its order.
fn instances(preview: &Preview) -> Vec<u32> {
    (preview.items.iter())
        .map(|i| i.spec.object.instance_number())
        .collect()
}

/// Confirm the dialog on screen at its tier, once drawn (one page, at
/// 120x40) and its guard passed.
async fn confirm(site: &mut Site) {
    let gate = previewed(&site.app).gate.clone();
    advance(&mut site.app, CONFIRM_GUARD);
    match gate {
        Gate::Allowed(Tier::T1) => site.press(KeyCode::Enter).await,
        Gate::Allowed(Tier::T2) => site.press(KeyCode::Char('y')).await,
        Gate::Allowed(Tier::T3) => {
            type_text(&mut site.app, &LAB.to_string());
            site.press(KeyCode::Enter).await;
        }
        Gate::Blocked(why) => panic!("blocked: {why}"),
    }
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
    let mut site = armed_site_with(dir.path(), points(count)).await;
    let mut call = asking(dir.path(), batch(2, count)).await;
    site.pump_until(|app| shown(app).is_some()).await;
    let preview = previewed(&site.app);
    assert_eq!(preview.gate, Gate::Allowed(Tier::T2));
    let objects = instances(preview);
    assert_eq!(objects, (1..=count).collect::<Vec<u32>>(), "sent as asked");
    let first = screen(&mut site.app, 80, 24);
    assert_snapshot!("agent_batch_first_page_80x24", first);
    site.app.now += CONFIRM_GUARD;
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

/// Esc after paging part of an agent's batch declines it once: the
/// agent's call ends `declined`, the audit log holds one decline (the
/// agent's session records it; the TUI leaves it to that session), and
/// nothing is sent.
#[tokio::test(start_paused = true)]
async fn esc_after_paging_an_agents_batch_declines_it_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut site = armed_site_with(dir.path(), points(20)).await;
    let mut call = asking(dir.path(), batch(2, 20)).await;
    site.pump_until(|app| shown(app).is_some()).await;
    for _ in 0..2 {
        screen(&mut site.app, 80, 24);
        site.app.now += CONFIRM_GUARD;
        site.press(KeyCode::PageDown).await;
    }
    let third = screen(&mut site.app, 80, 24);
    assert!(third.contains("Page 3 of "), "{third}");
    site.press(KeyCode::Esc).await;
    let (_agent, answer) = site.pump_while(&mut call).await;
    let body = &answer["result"]["structuredContent"];
    assert_eq!(body["reason"], "declined", "{answer}");
    assert!(shown(&site.app).is_none(), "{:?}", site.app.overlay);
    let recorded = events(dir.path());
    let declines = recorded.iter().filter(|e| *e == "declined").count();
    assert_eq!(declines, 1, "{recorded:?}");
    assert_eq!(writes_sent(&site), 0);
    site.stop().await;
}

/// The #3050 review's case: an agent writes AV:1's Description, then
/// AV:2's, and reverts both. Its dialog lists AV:2 first, under a line
/// saying a WriteProperty goes for each, newest first, and the desk
/// reverts them in that order, as its audit records show.
#[tokio::test(start_paused = true)]
async fn an_agents_revert_is_listed_as_it_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    let mut site = armed_site_with(dir.path(), points(2)).await;
    for (id, n) in [(2, 1), (3, 2)] {
        let mut call = asking(dir.path(), described(id, n, &format!("agent {n}"))).await;
        site.pump_until(|app| shown(app).is_some()).await;
        confirm(&mut site).await;
        let (_agent, answer) = site.pump_while(&mut call).await;
        assert_eq!(answer["result"]["isError"], json!(false), "{answer}");
    }
    let wrote: Vec<(u64, u32)> = (site.app.safety.ledger.iter())
        .map(|e| (e.id, e.instance))
        .collect();
    assert_eq!(wrote, [(1, 1), (2, 2)], "entry n wrote AV:n");
    let mut call = asking(dir.path(), revert(4, &[1, 2])).await;
    site.pump_until(|app| shown(app).is_some()).await;
    assert_eq!(instances(previewed(&site.app)), [2, 1], "newest first");
    let text = screen(&mut site.app, 80, 24);
    let at = |label: &str| (text.find(label)).unwrap_or_else(|| panic!("{label:?} in\n{text}"));
    let newest = at("device 100 analog-value 2 description");
    assert!(
        newest < at("device 100 analog-value 1 description"),
        "{text}"
    );
    for line in ["2 WriteProperty requests to device 100 at", "newest first:"] {
        assert!(text.contains(line), "{line:?} in\n{text}");
    }
    confirm(&mut site).await;
    let (_agent, answer) = site.pump_while(&mut call).await;
    assert_eq!(answer["result"]["isError"], json!(false), "{answer}");
    let sent: Vec<u64> = (audit(dir.path()).iter())
        .filter(|r| r["event"] == "revert")
        .filter_map(|r| r["ledger_id"].as_u64())
        .collect();
    assert_eq!(sent, [2, 1], "sent as listed");
    site.stop().await;
}

/// The name an agent's client gives itself is kept to the banner's row
/// (#3002), so no part of it starts a row as a value's label would.
#[tokio::test(start_paused = true)]
async fn an_agents_name_keeps_to_the_banners_row() {
    let dir = tempfile::tempdir().unwrap();
    let mut site = armed_site_with(dir.path(), points(1)).await;
    let path = bacnet_mcp::attach::socket_path(dir.path()).unwrap();
    let mut agent = attached_as(&path, "Assistant of the site  writes: 5").await;
    let call = tokio::spawn(async move { agent.request(described(2, 1, "x")).await });
    site.pump_until(|app| shown(app).is_some()).await;
    let text = screen(&mut site.app, 80, 24);
    let rows: Vec<&str> = text.lines().collect();
    let at = rows.iter().position(|row| row.contains("AGENT REQUEST"));
    let at = at.unwrap_or_else(|| panic!("the banner in\n{text}"));
    assert!(rows[at].contains("Assistant of the site"), "{text}");
    assert!(rows[at].contains('…'), "{text}");
    assert!(rows[at + 1].contains("│ Queue: "), "{text}");
    call.abort();
    site.stop().await;
}
