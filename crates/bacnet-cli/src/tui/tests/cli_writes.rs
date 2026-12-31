//! The one-shot `write` and `writem` on a profile's ledger (#2979), against
//! the lab device on the in-memory site, from a client of their own at
//! 10.0.0.2: each tier at a terminal and off one, a batch of mixed tiers,
//! priority 6 refused, the ledger and the audit log as the CLI's writer, a
//! refusal while the TUI holds the workspace, and the TUI on the profile
//! reverting what the CLI wrote. On paused time.

use std::path::Path;

use bacnet_client::client::BACnetClient;
use bacnet_ops::DeviceAddress;
use bacnet_tool::safety::ledger::{Ledger, Origin};
use bacnet_tool::safety::{Gate, Outcome, Tier};
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use ratatui::crossterm::event::KeyCode;
use serde_json::Value;

use super::site::{ClientLimits, Quirks, Server, Site, bounded, hub_port};
use super::writes::{LAB, LAB_MAC, WRITE_PROPERTY_MULTIPLE, ao1, arm, audit, modal, options};
use super::writes::{slot, writes_sent};
use super::*;
use crate::commands::write::desk::{Asked, Done, Request, open, send};
use crate::commands::write::profile::Workspace;
use crate::core::guard::tier_tests::Typed;
use crate::core::guard::{Policy, Reason, Refusal};
use crate::core::writer::principal;
use crate::destination::Destination;
use crate::heap::boxed;
use crate::tui::app::safety::{CONFIRM_GUARD, Modal};
use crate::tui::profile::Safety;
use crate::tui::safety::Change;

/// The one-shot client's port.
const CLI_MAC: [u8; 6] = [10, 0, 0, 2, 0xBA, 0xC0];

/// Profile `lab`'s workspace in `dir`.
pub(super) fn workspace(dir: &Path, dangerous: bool) -> Workspace {
    Workspace {
        name: "lab".into(),
        dir: dir.to_owned(),
        dangerous,
        transport: "BIP",
        local: "10.0.0.2:47808".into(),
    }
}

/// A one-shot client on `site`'s hub.
pub(super) async fn one_shot(site: &Site) -> BACnetClient<TestTransport> {
    let client = BACnetClient::generic_builder()
        .transport(hub_port(&site.hub, [10, 0, 0, 2], Quirks::default()))
        .apdu_timeout_ms(2_000);
    bounded(boxed(|| client.build())).await.unwrap()
}

/// The lab site, with no profile of its own: the TUI holds no workspace.
pub(super) async fn site() -> Site {
    Site::start_with(vec![Server::lab(100, LAB)], ClientLimits::default()).await
}

/// `object`'s Present_Value set to `value` at `priority`.
pub(super) fn pv(object: ObjectIdentifier, value: &str, priority: Option<u8>) -> Asked {
    Asked {
        object,
        property: PropertyIdentifier::PRESENT_VALUE,
        index: None,
        value: value.into(),
        priority,
    }
}

pub(super) fn av1() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 1).unwrap()
}

/// `writes` as a `write` (one) or a `writem` (more), under
/// `--allow-write`, `--accept-tier` at `accept` and `--yes` as given.
pub(super) fn request(writes: Vec<Asked>, accept: Option<Tier>, yes: bool) -> Request {
    let batch = writes.len() > 1;
    Request {
        command: if batch { "writem" } else { "write" },
        writes,
        batch,
        policy: Policy {
            allow_write: true,
            yes,
            accept,
        },
    }
}

/// Send `request` to the lab device, by its address alone, from `client`
/// on profile `lab` in `dir`, answering through `typed`.
pub(super) async fn wrote(
    client: &BACnetClient<TestTransport>,
    dir: &Path,
    dangerous: bool,
    request: Request,
    typed: &mut Typed,
) -> Result<Done, Box<dyn std::error::Error>> {
    let to = Destination {
        address: DeviceAddress::local(&LAB_MAC).unwrap(),
        instance: None,
    };
    sent_to(client, &workspace(dir, dangerous), to, request, typed).await
}

/// Send `request` to `to` from `client` on `workspace`, its desk opened
/// first, as the write guard opens it before the transport is built.
pub(super) async fn sent_to(
    client: &BACnetClient<TestTransport>,
    workspace: &Workspace,
    to: Destination,
    request: Request,
    typed: &mut Typed,
) -> Result<Done, Box<dyn std::error::Error>> {
    let mut desk = open(workspace, request.command, principal())?;
    boxed(|| send(client, workspace, &mut desk, &to, request, typed)).await
}

/// The refusal a send came to.
pub(super) fn refusal(result: Result<Done, Box<dyn std::error::Error>>) -> Refusal {
    match result {
        Ok(done) => panic!("sent: {done:?}"),
        Err(error) => *error
            .downcast::<Refusal>()
            .unwrap_or_else(|e| panic!("{e}")),
    }
}

/// Every audit record of event `event`.
pub(super) fn records(dir: &Path, event: &str) -> Vec<Value> {
    audit(dir)
        .into_iter()
        .filter(|record| record["event"] == event)
        .collect()
}

/// A T1 change off a terminal goes on `--allow-write` alone, asking
/// nothing: the device's instance read at its address, the write, one
/// ledger entry as the CLI's writer (the OS user), and the audit records
/// naming it.
#[tokio::test(start_paused = true)]
async fn t1_goes_on_allow_write_and_is_recorded_as_the_clis() {
    let dir = tempfile::tempdir().unwrap();
    let site = site().await;
    let client = one_shot(&site).await;
    let mut piped = Typed::new(false, &[]);
    let write = request(vec![pv(ao1(), "42", Some(12))], None, false);
    let done = wrote(&client, dir.path(), false, write, &mut piped).await;
    let done = done.unwrap();
    assert_eq!((done.device, done.tier), (LAB, Tier::T1));
    let [sent] = done.sent.as_slice() else {
        panic!("{done:?}");
    };
    assert_eq!(sent.outcome, Outcome::Ack);
    assert!(piped.prompts.is_empty());
    assert_eq!(slot(&site, 12).await, PropertyValue::Real(42.0));
    let ledger = Ledger::open(dir.path()).unwrap();
    let [entry] = ledger.entries() else {
        panic!("{:?}", ledger.entries());
    };
    assert_eq!(entry.origin, Origin::cli(principal()));
    assert_eq!(sent.entry, Some(entry.id));
    let [write]: [Value; 1] = records(dir.path(), "write").try_into().unwrap();
    assert_eq!(write["front_end"], "cli", "{write}");
    assert_eq!(write["principal"], principal().as_str(), "{write}");
    assert_eq!(write["command"], "write", "{write}");
    assert_eq!(write["tier"], "T1", "{write}");
    assert_eq!(write["level"], "write-session", "{write}");
    assert_eq!(write["outcome"]["result"], "ack", "{write}");
    assert_eq!(records(dir.path(), "sending").len(), 1);
    client.stop().await.unwrap();
    site.stop().await;
}

/// A T2 change off a terminal is refused, naming `--accept-tier t2`,
/// whether `--yes` is given or not: nothing is sent and each refusal is
/// audited. With `--accept-tier t2` it goes, asking nothing.
#[tokio::test(start_paused = true)]
async fn t2_off_a_terminal_needs_accept_tier_t2() {
    let dir = tempfile::tempdir().unwrap();
    let site = site().await;
    let client = one_shot(&site).await;
    for yes in [false, true] {
        let mut piped = Typed::new(false, &[]);
        let write = request(vec![pv(ao1(), "42", Some(8))], None, yes);
        let refusal = refusal(wrote(&client, dir.path(), false, write, &mut piped).await);
        assert_eq!(refusal.reason, Reason::TierNotAccepted);
        assert_eq!(refusal.missing, ["--accept-tier t2"]);
        assert_eq!(refusal.tier, Some(Tier::T2));
    }
    assert_eq!(writes_sent(&site), 0);
    let refused = records(dir.path(), "write");
    assert_eq!(refused.len(), 2);
    for record in &refused {
        assert_eq!(record["outcome"]["result"], "refused", "{record}");
        let why = &record["outcome"]["why"];
        assert_eq!(why["reason"], "tier-not-accepted", "{record}");
        assert_eq!(record["front_end"], "cli", "{record}");
    }
    assert!(Ledger::open(dir.path()).unwrap().entries().is_empty());
    let mut piped = Typed::new(false, &[]);
    let write = request(vec![pv(ao1(), "42", Some(8))], Some(Tier::T2), false);
    let done = wrote(&client, dir.path(), false, write, &mut piped).await;
    assert_eq!(done.unwrap().tier, Tier::T2);
    assert_eq!(slot(&site, 8).await, PropertyValue::Real(42.0));
    client.stop().await.unwrap();
    site.stop().await;
}

/// At a terminal T2 shows the preview and asks for `y`, and T3 asks for
/// the device instance, as the TUI does. A wrong answer sends nothing and
/// is audited as declined; the right one sends it.
#[tokio::test(start_paused = true)]
async fn at_a_terminal_t2_and_t3_are_typed_as_in_the_tui() {
    let dir = tempfile::tempdir().unwrap();
    let site = site().await;
    let client = one_shot(&site).await;
    for (priority, tier, wrong, right) in [(8, "T2", "n", "y"), (1, "T3", "y", "100")] {
        let write = || request(vec![pv(ao1(), "42", Some(priority))], None, false);
        let before = writes_sent(&site);
        let mut tty = Typed::new(true, &[wrong]);
        let refusal = refusal(wrote(&client, dir.path(), false, write(), &mut tty).await);
        assert_eq!(refusal.reason, Reason::NotConfirmed);
        assert_eq!(writes_sent(&site), before, "nothing sent");
        let mut tty = Typed::new(true, &[right]);
        let done = wrote(&client, dir.path(), false, write(), &mut tty).await;
        assert_eq!(format!("{:?}", done.unwrap().tier), tier);
        let [prompt] = tty.prompts.as_slice() else {
            panic!("{:?}", tty.prompts);
        };
        let head =
            format!("Confirm this {tier} BACnet write, one WriteProperty to device {LAB} at ");
        assert!(prompt.starts_with(&head), "{prompt}");
        let target =
            format!("- device {LAB} analog-output 1 present-value @{priority}\n  now:    ");
        assert!(prompt.contains(&target), "{prompt}");
        assert_eq!(
            slot(&site, priority.into()).await,
            PropertyValue::Real(42.0)
        );
    }
    let declined = records(dir.path(), "declined");
    assert_eq!(declined.len(), 2);
    assert_eq!(declined[0]["why"], "not confirmed");
    assert_eq!(declined[1]["tier"], "T3");
    client.stop().await.unwrap();
    site.stop().await;
}

/// A writem batch is at least T2, even of T1 writes, so off a terminal
/// it needs `--accept-tier t2`; with a T3 write in it `t2` is not enough
/// and `t3` sends it as one WritePropertyMultiple, each write an entry.
#[tokio::test(start_paused = true)]
async fn a_writem_batch_takes_its_strongest_tier() {
    let dir = tempfile::tempdir().unwrap();
    let site = site().await;
    let client = one_shot(&site).await;
    let t1s = || vec![pv(ao1(), "41", Some(12)), pv(av1(), "7", None)];
    let mixed = || vec![pv(ao1(), "41", Some(1)), pv(av1(), "7", None)];
    for (writes, accept, flag) in [
        (t1s(), None, "--accept-tier t2"),
        (mixed(), None, "--accept-tier t3"),
        (mixed(), Some(Tier::T2), "--accept-tier t3"),
    ] {
        let mut piped = Typed::new(false, &[]);
        let batch = request(writes, accept, true);
        let refusal = refusal(wrote(&client, dir.path(), false, batch, &mut piped).await);
        assert_eq!(refusal.reason, Reason::TierNotAccepted);
        assert_eq!(refusal.missing, [flag]);
        assert_eq!(refusal.command, "writem");
    }
    assert_eq!(writes_sent(&site), 0);
    let mut piped = Typed::new(false, &[]);
    let batch = request(mixed(), Some(Tier::T3), false);
    let done = wrote(&client, dir.path(), false, batch, &mut piped).await;
    let done = done.unwrap();
    assert_eq!(done.tier, Tier::T3);
    let outcomes: Vec<&Outcome> = done.sent.iter().map(|s| &s.outcome).collect();
    assert_eq!(outcomes, [&Outcome::Ack, &Outcome::Ack]);
    let services = site.hub.services_to(&LAB_MAC);
    let batches = services.iter().filter(|s| **s == WRITE_PROPERTY_MULTIPLE);
    assert_eq!(batches.count(), 1);
    assert_eq!(slot(&site, 1).await, PropertyValue::Real(41.0));
    assert_eq!(Ledger::open(dir.path()).unwrap().entries().len(), 2);
    client.stop().await.unwrap();
    site.stop().await;
}

/// Priority 6 is refused on a profile without `dangerous`, whatever
/// `--accept-tier` says, and goes at T3 on one with it.
#[tokio::test(start_paused = true)]
async fn priority_6_needs_a_dangerous_profile() {
    let dir = tempfile::tempdir().unwrap();
    let site = site().await;
    let client = one_shot(&site).await;
    let write = || request(vec![pv(ao1(), "42", Some(6))], Some(Tier::T3), false);
    let mut piped = Typed::new(false, &[]);
    let refusal = refusal(wrote(&client, dir.path(), false, write(), &mut piped).await);
    assert_eq!(refusal.reason, Reason::Blocked);
    assert!(
        refusal.message.contains("priority 6"),
        "{}",
        refusal.message
    );
    assert_eq!(writes_sent(&site), 0);
    let done = wrote(&client, dir.path(), true, write(), &mut piped).await;
    assert_eq!(done.unwrap().tier, Tier::T3);
    assert_eq!(slot(&site, 6).await, PropertyValue::Real(42.0));
    client.stop().await.unwrap();
    site.stop().await;
}

/// While the TUI holds the profile's workspace a one-shot write is
/// refused before anything is sent, not even the device's instance read,
/// and the refusal is audited as the CLI's. (Here the client is built
/// first; `tests/cli_write_tiers.rs` shows the real command refused before
/// its transport is.)
#[tokio::test(start_paused = true)]
async fn a_write_is_refused_while_the_tui_holds_the_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let options = options(dir.path(), Safety::default(), false);
    let servers = vec![Server::lab(100, LAB)];
    let mut site = Site::start_with_options(servers, ClientLimits::default(), options).await;
    site.pump_until(|app| app.safety.policy.is_some()).await;
    let client = one_shot(&site).await;
    let mut piped = Typed::new(false, &[]);
    let write = request(vec![pv(ao1(), "42", Some(12))], None, false);
    let refusal = refusal(wrote(&client, dir.path(), false, write, &mut piped).await);
    assert_eq!(refusal.reason, Reason::WorkspaceLocked);
    assert!(refusal.message.contains("in use"), "{}", refusal.message);
    assert_eq!(site.hub.frames_from(&CLI_MAC), 0, "nothing sent");
    let [refused]: [Value; 1] = records(dir.path(), "write").try_into().unwrap();
    assert_eq!(refused["front_end"], "cli", "{refused}");
    let why = &refused["outcome"]["why"];
    assert_eq!(why["reason"], "workspace-locked", "{refused}");
    client.stop().await.unwrap();
    site.stop().await;
}

/// The TUI on the profile lists what the CLI wrote as the CLI's, and
/// reverts it in an armed session, confirmed at its tier.
#[tokio::test(start_paused = true)]
async fn the_tui_on_the_profile_reverts_a_cli_write() {
    let dir = tempfile::tempdir().unwrap();
    let first = site().await;
    let client = one_shot(&first).await;
    let mut piped = Typed::new(false, &[]);
    let write = request(vec![pv(ao1(), "42", Some(12))], None, false);
    wrote(&client, dir.path(), false, write, &mut piped)
        .await
        .unwrap();
    client.stop().await.unwrap();
    first.stop().await;

    // The TUI opens the profile over a device holding what was written.
    let options = options(dir.path(), Safety::default(), false);
    let servers = vec![Server::lab(100, LAB)];
    let mut site = Site::start_with_options(servers, ClientLimits::default(), options).await;
    {
        let origin = bacnet_objects::command_source::CommandOrigin::Local {
            owner_device: ObjectIdentifier::new(ObjectType::DEVICE, LAB).unwrap(),
            initiating_object: None,
        };
        let mut db = site.server(0).database().write().await;
        let object = db.get_mut(&ao1()).unwrap();
        let (pv, written) = (PropertyIdentifier::PRESENT_VALUE, PropertyValue::Real(42.0));
        object
            .write_property_from(pv, None, written, Some(12), &origin)
            .unwrap();
    }
    site.pump_until(|app| app.safety.policy.is_some()).await;
    let origins: Vec<&Origin> = site.app.safety.ledger.iter().map(|e| &e.origin).collect();
    assert_eq!(origins, [&Origin::cli(principal())]);
    // (Its run is this test's, so the TUI doesn't open the ledger on its
    // own as it would for a write another process left.)
    arm(&mut site).await;
    site.press(KeyCode::Char('u')).await;
    let listed = screen(&mut site.app, 120, 40);
    let mark = format!("[cli: \"{}\"]", principal());
    assert!(listed.contains(&mark), "{listed}");
    site.press(KeyCode::Char('R')).await;
    let asking = match modal(&site.app) {
        Some(Modal::Confirm {
            change: change @ Change::Revert(_),
            ..
        }) => Some((change.device(), change.gate())),
        _ => None,
    };
    assert_eq!(asking, Some((LAB, Gate::Allowed(Tier::T1))));
    advance(&mut site.app, CONFIRM_GUARD);
    site.press(KeyCode::Enter).await;
    site.pump_until(|app| app.safety.ledger.is_empty() && app.safety.pending.is_none())
        .await;
    assert_eq!(slot(&site, 12).await, PropertyValue::Null);
    site.stop().await;
}
