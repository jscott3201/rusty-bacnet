//! Revert-all at the tier of what it sends (#2968): a person's own T1
//! changes on the ledger's `y`, armed or not; anything else only in an
//! armed session, through the confirmation dialog once per device at the
//! tier of its strongest change, nothing sent until the last is confirmed;
//! the exit guard's `r` the same way; and the worker reverting only what
//! was confirmed, never above the light `y` unarmed. On paused time,
//! against the lab device.

use std::path::Path;
use std::time::Duration;

use bacnet_types::primitives::PropertyValue;
use insta::assert_snapshot;
use ratatui::crossterm::event::KeyCode;

use super::site::{ClientLimits, Server, Site};
use super::writes::*;
use super::writes_ledger::{earlier, leave_ledger};
use super::*;
use crate::tui::app::safety::revert::REVERT_ARM_HINT;
use crate::tui::app::safety::{CONFIRM_GUARD, Modal};
use crate::tui::profile::Safety;
use crate::tui::safety::ledger::{Entry, Ledger, Origin, State};
use crate::tui::safety::{Change, Gate, Outcome, SafetyCommand, SafetyEvent, Tier};
use crate::tui::worker::write::STALE;
use serde_json::json;

/// The lab site over the ledger an earlier run left holding `entries`,
/// with the ledger view a session opens with.
async fn over(dir: &Path, entries: &[Entry]) -> Site {
    leave_ledger(dir, entries);
    let options = options(dir, Safety::default(), false);
    let servers = vec![Server::lab(100, LAB)];
    let mut site = Site::start_with_options(servers, ClientLimits::default(), options).await;
    site.pump_until(|app| app.safety.policy.is_some()).await;
    assert!(matches!(modal(&site.app), Some(Modal::Ledger { .. })));
    site
}

/// AO:1 commanded at `priority` by an earlier run: entry `id`, its `id`th
/// write.
fn at(id: u64, priority: u8) -> Entry {
    Entry {
        id,
        seq: id,
        priority: Some(priority),
        ..earlier(State::Applied)
    }
}

/// The revert-all dialog on screen: its device and tier.
fn asking(app: &App) -> Option<(u32, Gate)> {
    match modal(app) {
        Some(Modal::Confirm {
            change: change @ Change::Revert(_),
            ..
        }) => Some((change.device(), change.gate())),
        _ => None,
    }
}

/// Unarmed, `R` (and the exit guard's `r`) over a T2 change of one's own
/// says to arm and sends nothing. Armed, `R` opens the T2 confirmation,
/// where a T1 key sends nothing and `y` reverts it.
#[tokio::test(start_paused = true)]
async fn a_t2_change_needs_an_armed_session_and_its_tiers_key() {
    let dir = tempfile::tempdir().unwrap();
    let mut site = over(dir.path(), &[at(1, 8)]).await;
    site.press(KeyCode::Char('R')).await;
    let Some(Modal::Ledger { notice, confirm }) = modal(&site.app) else {
        panic!("{:?}", modal(&site.app));
    };
    assert_eq!(
        (notice.as_deref(), *confirm),
        (Some(REVERT_ARM_HINT), false)
    );
    site.press(KeyCode::Char('y')).await;
    site.press(KeyCode::Esc).await;
    site.press(KeyCode::Char('q')).await;
    site.press(KeyCode::Char('r')).await;
    let hint = Some(REVERT_ARM_HINT.to_string());
    assert_eq!(modal(&site.app), Some(&Modal::ExitGuard(hint)));
    site.press(KeyCode::Esc).await;
    site.run_for(Duration::from_millis(100)).await;
    assert_eq!(writes_sent(&site), 0);
    assert!(!site.app.quit);

    arm(&mut site).await;
    site.press(KeyCode::Char('u')).await;
    site.press(KeyCode::Char('R')).await;
    assert_eq!(asking(&site.app), Some((LAB, Gate::Allowed(Tier::T2))));
    advance(&mut site.app, CONFIRM_GUARD);
    site.press(KeyCode::Enter).await;
    site.run_for(Duration::from_millis(100)).await;
    assert!(asking(&site.app).is_some(), "Enter is T1's key");
    assert_eq!(writes_sent(&site), 0);
    site.press(KeyCode::Char('y')).await;
    site.pump_until(|app| app.safety.ledger.is_empty() && app.safety.pending.is_none())
        .await;
    assert_eq!(writes_sent(&site), 1);
    assert_eq!(slot(&site, 8).await, PropertyValue::Null);
    site.stop().await;
}

/// An agent's T3 change on another device and a person's own T1 change
/// on the lab device: one confirmation each, the newest's device first
/// (its instance typed), and nothing sent until the second is confirmed;
/// its key guard starts again, so a key typed ahead doesn't count.
#[tokio::test(start_paused = true)]
async fn each_device_is_confirmed_on_its_own_and_nothing_goes_until_the_last() {
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = bacnet_ops::DeviceAddress::local(&[10, 0, 0, 9, 0xBA, 0xC0]).unwrap();
    let agents = Entry {
        device: 4194,
        address: Some(elsewhere),
        origin: Origin::mcp("agent"),
        ..at(2, 1)
    };
    let mut site = over(dir.path(), &[at(1, 12), agents]).await;
    site.press(KeyCode::Esc).await;
    arm(&mut site).await;
    site.press(KeyCode::Char('u')).await;
    site.press(KeyCode::Char('R')).await;
    assert_eq!(asking(&site.app), Some((4194, Gate::Allowed(Tier::T3))));
    assert_snapshot!("revert_two_devices_120x40", screen(&mut site.app, 120, 40));
    advance(&mut site.app, CONFIRM_GUARD);
    type_text(&mut site.app, "4194");
    site.press(KeyCode::Enter).await;
    assert_eq!(asking(&site.app), Some((LAB, Gate::Allowed(Tier::T1))));
    site.press(KeyCode::Enter).await;
    site.run_for(Duration::from_millis(100)).await;
    assert!(asking(&site.app).is_some(), "too soon: dropped");
    assert_eq!(writes_sent(&site), 0, "nothing until the last");
    advance(&mut site.app, CONFIRM_GUARD);
    site.press(KeyCode::Enter).await;
    site.pump_until(|app| app.safety.pending.is_none()).await;
    assert_eq!(writes_sent(&site), 1, "the lab device's");
    let left: Vec<u64> = site.app.safety.ledger.iter().map(|e| e.id).collect();
    assert_eq!(left, [2], "the device that never answered");
    site.stop().await;
}

/// The first device confirmed and the second declined: nothing is sent,
/// and the record names every entry of the revert, the first device's
/// too (#2988), with the device declined.
#[tokio::test(start_paused = true)]
async fn a_declined_device_audits_the_whole_revert() {
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = bacnet_ops::DeviceAddress::local(&[10, 0, 0, 9, 0xBA, 0xC0]).unwrap();
    let agents = Entry {
        device: 4194,
        address: Some(elsewhere),
        origin: Origin::mcp("agent"),
        ..at(2, 1)
    };
    let mut site = over(dir.path(), &[at(1, 12), agents]).await;
    site.press(KeyCode::Esc).await;
    arm(&mut site).await;
    site.press(KeyCode::Char('u')).await;
    site.press(KeyCode::Char('R')).await;
    advance(&mut site.app, CONFIRM_GUARD);
    type_text(&mut site.app, "4194");
    site.press(KeyCode::Enter).await;
    assert_eq!(asking(&site.app), Some((LAB, Gate::Allowed(Tier::T1))));
    site.press(KeyCode::Esc).await;
    site.run_for(Duration::from_millis(100)).await;
    assert_eq!(writes_sent(&site), 0);
    let records = audit(dir.path());
    let declined = records.iter().find(|r| r["event"] == "declined").unwrap();
    assert_eq!(declined["revert"], json!([2, 1]), "{declined}");
    assert_eq!(declined["device"], json!(LAB), "{declined}");
    site.stop().await;
}

/// The worker reverts only what was confirmed, as it was shown, and
/// refuses a change above the light `y` while the session isn't armed,
/// whatever the command carries.
#[tokio::test(start_paused = true)]
async fn the_worker_reverts_only_what_was_confirmed_and_never_unarmed() {
    let dir = tempfile::tempdir().unwrap();
    let mut site = over(dir.path(), &[at(1, 8)]).await;
    let shown = site.app.safety.ledger.clone();
    let mut changed = shown.clone();
    changed[0].written.text = "41".into();
    let reverted = |req| move |event: &WorkerEvent| matches!(event, WorkerEvent::Safety(SafetyEvent::Reverted { req: r, .. }) if *r == req);
    let revert = |req, entries| vec![Command::Safety(SafetyCommand::Revert { req, entries })];
    site.send(revert(7, shown.clone())).await;
    site.pump_events_until(reverted(7)).await;
    assert_eq!(writes_sent(&site), 0, "not armed");
    site.press(KeyCode::Esc).await;
    arm(&mut site).await;
    site.send(revert(8, Vec::new())).await;
    site.pump_events_until(reverted(8)).await;
    // One the ledger changed since it was confirmed is left as stale,
    // reported and audited (#2988).
    site.send(revert(9, changed)).await;
    let mut left = Vec::new();
    site.pump_events_until(|event| match event {
        WorkerEvent::Safety(SafetyEvent::Reverted {
            req: 9, left: l, ..
        }) => {
            left.clone_from(l);
            true
        }
        _ => false,
    })
    .await;
    let [left] = left.as_slice() else {
        panic!("{left:?}");
    };
    assert_eq!(
        (&left.label, &left.outcome),
        (&shown[0].label(), &Outcome::NotSent(STALE.into()))
    );
    let records = audit(dir.path());
    let stale = records.iter().rfind(|r| r["event"] == "declined").unwrap();
    assert_eq!(
        (&stale["why"], &stale["revert"]),
        (&json!("stale"), &json!([1]))
    );
    assert_eq!(writes_sent(&site), 0, "none confirmed as it is");
    assert_eq!(Ledger::open(dir.path()).unwrap().entries(), shown);
    site.send(revert(10, shown)).await;
    site.pump_events_until(reverted(10)).await;
    assert_eq!(writes_sent(&site), 1);
    assert!(Ledger::open(dir.path()).unwrap().entries().is_empty());
    site.stop().await;
}
