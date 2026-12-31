//! A revert over stdio is a write (#2968): each entry's revert takes the
//! tier of the write that puts its old value back, is confirmed by the
//! client only at T1, is covered by a plan only where the plan covers that
//! write, and leaves the rest for a person; the desk reads each slot first
//! and leaves one another commander took since. Against the lab device, on
//! paused time.

use std::time::Duration;

use bacnet_tool::safety::desk::CHANGED;
use bacnet_tool::safety::ledger::{Ledger, Origin, Place, testing};
use bacnet_tool::safety::{Effect, Gate, Occupancy, Planned, Stored, Tier, WriteSpec, run_id};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use serde_json::{Value, json};

use super::plan::{authorized, plan};
use super::writes::{answered, audit, call, command, one, slot, writes};
use super::{LAB, LAB_MAC, Lab};
use crate::policy::ArmMode;

/// Ledger entries of this principal's, as earlier writes would have left
/// them: AO:1's Present_Value `value` at each `priority` over an empty
/// slot, each commanded on the lab device too. Their ids, in order.
pub(super) async fn ours(lab: &Lab, dir: &std::path::Path, writes: &[(u8, f32)]) -> Vec<u64> {
    let mut ids = Vec::new();
    for &(priority, value) in writes {
        let item = pv(priority, value, None);
        ids.push(recorded(lab, dir, &item, &Origin::mcp("tester")).await);
    }
    ids
}

/// `item` recorded in the ledger in `dir` as `writer`'s and applied, and
/// commanded on the lab device; its entry's id.
pub(super) async fn recorded(
    lab: &Lab,
    dir: &std::path::Path,
    item: &Planned,
    writer: &Origin,
) -> u64 {
    let mut ledger = Ledger::open(dir).unwrap();
    let id = testing::begin(&mut ledger, item, run_id(), "t", Place::default(), writer);
    testing::finish(&mut ledger, id, Some(true), &[]);
    ledger.save().unwrap();
    let value: f32 = item.value.text.parse().unwrap();
    command(lab, value, item.priority.unwrap()).await;
    id
}

/// AO:1's Present_Value `value` at `priority` over `before` (none: an
/// empty slot).
pub(super) fn pv(priority: u8, value: f32, before: Option<f32>) -> Planned {
    let stored = |value: f32| {
        let mut bytes = vec![0x44];
        bytes.extend(value.to_be_bytes());
        Stored {
            bytes,
            text: value.to_string(),
        }
    };
    Planned {
        spec: WriteSpec {
            address: bacnet_ops::DeviceAddress::local(&LAB_MAC).unwrap(),
            device: LAB,
            object: ObjectIdentifier::new(ObjectType::ANALOG_OUTPUT, 1).unwrap(),
            property: PropertyIdentifier::PRESENT_VALUE,
            index: None,
            value: Some(value.to_string()),
            priority: Some(priority),
        },
        priority: Some(priority),
        value: stored(value),
        commandable: true,
        before: before.map(stored),
        occupancy: Occupancy::Empty,
        effect: Effect::NotPresentValue,
        out_of_service: None,
        notes: Vec::new(),
        gate: Gate::Allowed(Tier::T1),
        why: None,
        person_only: None,
    }
}

/// The ids left in the ledger.
fn left(dir: &std::path::Path) -> Vec<u64> {
    let ledger = Ledger::open(dir).unwrap();
    ledger.entries().iter().map(|e| e.id).collect()
}

/// The `revert` records: (ledger id, outcome result, reason).
fn reverts(dir: &std::path::Path) -> Vec<(Value, Value, Value)> {
    audit(dir)
        .into_iter()
        .filter(|r| r["event"] == "revert")
        .map(|r| {
            let id = r["ledger_id"].clone();
            let outcome = &r["outcome"];
            (id, outcome["result"].clone(), outcome["reason"].clone())
        })
        .collect()
}

/// The skipped entries' (id, reason).
fn skipped(body: &Value) -> Vec<(u64, String)> {
    body["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let reason = s["reason"].as_str().unwrap().to_string();
            (s["ledger_id"].as_u64().unwrap(), reason)
        })
        .collect()
}

/// Without a plan, the client confirms only T1 reverts: reverting all of
/// a T1 entry (priority 12), a T2 one (8) and a T3 one (1) asks for the
/// T1 entry alone, and the confirmation puts back only it. The T2 and T3
/// entries are left for a person, reported and audited as skipped, their
/// slots untouched; the ledger and the audit log agree. Reverting the T3
/// entry alone asks nothing and sends nothing.
#[tokio::test(start_paused = true)]
async fn a_t1_confirmation_never_reverts_a_t2_or_t3_entry() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    let [t1, t2, t3] = ours(&lab, dir.path(), &[(12, 42.5), (8, 30.0), (1, 20.0)])
        .await
        .try_into()
        .unwrap();
    let all = json!({ "all": true });
    let asked = call(&mut lab, "bacnet_revert", all.clone(), json!({})).await;
    assert_eq!(asked["resultType"], json!("input_required"), "{asked}");
    let message = asked["inputRequests"]["confirm"]["params"]["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(message.contains("present-value @12"), "{message}");
    assert!(
        !message.contains("@8") && !message.contains("@1 "),
        "{message}"
    );
    let reply = call(
        &mut lab,
        "bacnet_revert",
        all,
        answered(&asked["requestState"], "accept", true),
    )
    .await;
    assert_eq!(reply["isError"], json!(false), "{reply}");
    let body = &reply["structuredContent"];
    assert_eq!(
        (&body["reverted"], &body["left_for_a_person"]),
        (&json!(1), &json!(2)),
        "{body}"
    );
    let why = "needs-verified-approver".to_string();
    assert_eq!(skipped(body), [(t2, why.clone()), (t3, why)]);
    assert_eq!(slot(&lab, 12).await, PropertyValue::Null, "put back");
    assert_eq!(slot(&lab, 8).await, PropertyValue::Real(30.0), "left");
    assert_eq!(slot(&lab, 1).await, PropertyValue::Real(20.0), "left");
    assert_eq!(left(dir.path()), [t2, t3]);
    let skip = json!("skipped");
    let reason = json!("needs-verified-approver");
    assert_eq!(
        reverts(dir.path()),
        [
            (json!(t2), skip.clone(), reason.clone()),
            (json!(t3), skip, reason),
            (json!(t1), json!("ack"), Value::Null),
        ]
    );

    let before = lab.sends().len();
    let alone = call(
        &mut lab,
        "bacnet_revert",
        json!({ "entries": [t3] }),
        json!({}),
    )
    .await;
    assert!(
        alone.get("inputRequests").is_none(),
        "nothing asked: {alone}"
    );
    assert_eq!(alone["isError"], json!(false), "{alone}");
    let body = &alone["structuredContent"];
    assert_eq!(skipped(body), [(t3, "needs-verified-approver".into())]);
    assert_eq!(lab.sends().len(), before, "nothing sent, not even a read");
    assert_eq!(slot(&lab, 1).await, PropertyValue::Real(20.0));
    lab.stop().await;
}

/// With `mcp_arm = "never"` and no plan, a revert is refused as a write
/// is: even a T1 entry is left (`not-armed`), with nothing sent.
#[tokio::test(start_paused = true)]
async fn with_no_arming_and_no_plan_nothing_is_reverted() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Never)).await;
    lab.agent.initialize().await;
    let [t1] = ours(&lab, dir.path(), &[(12, 42.5)])
        .await
        .try_into()
        .unwrap();
    let reply = call(&mut lab, "bacnet_revert", json!({ "all": true }), json!({})).await;
    assert!(reply.get("inputRequests").is_none(), "{reply}");
    let body = &reply["structuredContent"];
    assert_eq!(skipped(body), [(t1, "not-armed".into())], "{body}");
    assert_eq!(slot(&lab, 12).await, PropertyValue::Real(42.5));
    assert_eq!(left(dir.path()), [t1]);
    lab.stop().await;
}

/// What confirmed a revert must still hold as it goes, as for a write: a
/// revert confirmed while a session was armed (so arming none) isn't sent
/// once that session has ended before the retry; the entry stays.
#[tokio::test(start_paused = true)]
async fn a_revert_confirmed_in_a_session_that_ended_is_not_sent() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    let first = call(&mut lab, "bacnet_write", one(json!(21), 12), json!({})).await;
    let done = call(
        &mut lab,
        "bacnet_write",
        one(json!(21), 12),
        answered(&first["requestState"], "accept", true),
    )
    .await;
    assert_eq!(done["isError"], json!(false), "{done}");
    let id = done["structuredContent"]["results"][0]["ledger_id"].clone();
    // A minute before the session's 15 minutes run out.
    tokio::time::sleep(Duration::from_secs(14 * 60)).await;
    let args = json!({ "entries": [id] });
    let asked = call(&mut lab, "bacnet_revert", args.clone(), json!({})).await;
    assert_eq!(asked["resultType"], json!("input_required"), "{asked}");
    tokio::time::sleep(Duration::from_secs(61)).await;
    let confirmed = answered(&asked["requestState"], "accept", true);
    let reply = call(&mut lab, "bacnet_revert", args, confirmed).await;
    let result = &reply["structuredContent"]["results"][0];
    assert_eq!(result["applied"], json!(false), "{reply}");
    let why = result["outcome"]["why"].as_str().unwrap_or_default();
    assert!(why.contains("session expired"), "{reply}");
    assert_eq!(
        slot(&lab, 12).await,
        PropertyValue::Real(21.0),
        "not undone"
    );
    assert_eq!(left(dir.path()).len(), 1);
    lab.stop().await;
}

/// A confirmation is bound to the entries it showed: one the ledger gains
/// before the retry changes what the revert would send, so the retry is
/// refused as stale and nothing goes.
#[tokio::test(start_paused = true)]
async fn a_confirmation_covers_only_the_entries_it_showed() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    ours(&lab, dir.path(), &[(12, 42.5)]).await;
    let all = json!({ "all": true });
    let asked = call(&mut lab, "bacnet_revert", all.clone(), json!({})).await;
    assert_eq!(asked["resultType"], json!("input_required"), "{asked}");
    ours(&lab, dir.path(), &[(13, 10.0)]).await;
    let confirmed = answered(&asked["requestState"], "accept", true);
    let reply = call(&mut lab, "bacnet_revert", all, confirmed).await;
    assert_eq!(
        reply["structuredContent"]["reason"],
        json!("stale"),
        "{reply}"
    );
    assert_eq!(slot(&lab, 12).await, PropertyValue::Real(42.5));
    assert_eq!(slot(&lab, 13).await, PropertyValue::Real(10.0));
    assert_eq!(left(dir.path()).len(), 2);
    lab.stop().await;
}

/// The confirmation is bound to each entry's address and to what its
/// write left, too: an entry that, between the ask and the retry, moved to
/// another address, or now says another value was written, is refused as
/// stale and nothing goes.
#[tokio::test(start_paused = true)]
async fn a_confirmation_is_stale_once_an_address_or_a_write_changes() {
    type Edit = fn(&mut Value);
    let edits: [(&str, Edit); 2] = [
        ("address", |entry| {
            entry["address"] = json!("10.0.0.3:47808")
        }),
        ("written", |entry| {
            entry["written"]["bytes"] = json!("4442200000")
        }),
    ];
    for (what, edit) in edits {
        let dir = tempfile::tempdir().unwrap();
        let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
        lab.agent.initialize().await;
        ours(&lab, dir.path(), &[(12, 42.5)]).await;
        let all = json!({ "all": true });
        let asked = call(&mut lab, "bacnet_revert", all.clone(), json!({})).await;
        assert_eq!(asked["resultType"], json!("input_required"), "{asked}");
        let path = dir.path().join(bacnet_tool::safety::ledger::FILE);
        let mut file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let before = file["entries"][0].clone();
        edit(&mut file["entries"][0]);
        assert_ne!(file["entries"][0], before, "{what}");
        std::fs::write(&path, file.to_string()).unwrap();
        let confirmed = answered(&asked["requestState"], "accept", true);
        let reply = call(&mut lab, "bacnet_revert", all, confirmed).await;
        let body = &reply["structuredContent"];
        assert_eq!(body["reason"], json!("stale"), "{what}: {reply}");
        assert_eq!(slot(&lab, 12).await, PropertyValue::Real(42.5), "{what}");
        assert_eq!(left(dir.path()).len(), 1, "{what}");
        lab.stop().await;
    }
}

/// A plan covers a revert only where it would cover the write: with
/// priorities 9 to 16 it puts back the entry at 12 at once (counted, no
/// prompt) and leaves the ones at 8 and 1, which it wouldn't have let the
/// agent write, `outside-plan`.
#[tokio::test(start_paused = true)]
async fn a_plan_covers_a_revert_only_as_it_covers_the_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = writes(dir.path(), ArmMode::Never);
    let mut grant = plan(10);
    grant.priorities = (9, 16);
    policy.writes.plan = authorized(dir.path(), grant.clone());
    let mut lab = Lab::start(policy).await;
    lab.agent.initialize().await;
    let [t1, t2, t3] = ours(&lab, dir.path(), &[(12, 42.5), (8, 30.0), (1, 20.0)])
        .await
        .try_into()
        .unwrap();
    let reply = call(&mut lab, "bacnet_revert", json!({ "all": true }), json!({})).await;
    assert!(reply.get("inputRequests").is_none(), "no prompt: {reply}");
    assert_eq!(reply["isError"], json!(false), "{reply}");
    let body = &reply["structuredContent"];
    let outside = "outside-plan".to_string();
    assert_eq!(skipped(body), [(t2, outside.clone()), (t3, outside)]);
    assert_eq!(body["reverted"], json!(1), "{body}");
    assert_eq!(slot(&lab, 12).await, PropertyValue::Null);
    assert_eq!(slot(&lab, 8).await, PropertyValue::Real(30.0));
    assert_eq!(slot(&lab, 1).await, PropertyValue::Real(20.0));
    assert_eq!(left(dir.path()), [t2, t3]);
    assert_eq!(grant.budget_used(dir.path()), Ok(1), "the revert counted");
    let records = audit(dir.path());
    let sent = records
        .iter()
        .find(|r| r["event"] == "revert" && r["ledger_id"] == json!(t1))
        .unwrap();
    assert_eq!(sent["confirmed_via"], json!("plan"), "{sent}");
    lab.stop().await;
}

/// The desk reads the slot first: once an operator has commanded the slot
/// our write held, the confirmed revert leaves it (not sent, saying it
/// changed since) and the entry stays; the operator's command stands.
#[tokio::test(start_paused = true)]
async fn a_slot_another_commander_took_is_not_relinquished() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    let [id] = ours(&lab, dir.path(), &[(12, 42.5)])
        .await
        .try_into()
        .unwrap();
    command(&lab, 50.0, 12).await;
    let reply = super::writes::revert(&mut lab, json!({ "entries": [id] })).await;
    assert_eq!(reply["isError"], json!(true), "{reply}");
    let result = &reply["structuredContent"]["results"][0];
    assert_eq!(result["applied"], json!(false), "{reply}");
    assert_eq!(result["outcome"]["why"], json!(CHANGED), "{reply}");
    assert_eq!(slot(&lab, 12).await, PropertyValue::Real(50.0), "theirs");
    assert_eq!(left(dir.path()), [id]);
    lab.stop().await;
}

/// One call names at most 100 entries, as its schema says (#2969): 101 are
/// refused before the ledger or the device is read or the client is asked,
/// though the one that exists is this principal's; 100 get as far as the
/// ledger, which hasn't the second.
#[tokio::test(start_paused = true)]
async fn more_entries_than_the_limit_are_refused_unsent() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    let [id] = ours(&lab, dir.path(), &[(12, 42.5)])
        .await
        .try_into()
        .unwrap();
    let before = lab.sends().len();
    for (count, says) in [
        (101, "at most 100 entries a call; 101 given".to_string()),
        (100, format!("no ledger entry {}", id + 1)),
    ] {
        let ids: Vec<u64> = (id..id + count).collect();
        let args = json!({ "entries": ids });
        let reply = call(&mut lab, "bacnet_revert", args, json!({})).await;
        let body = &reply["structuredContent"];
        assert_eq!(body["error"], json!("invalid-argument"), "{reply}");
        assert_eq!(body["field"], json!("entries"), "{reply}");
        assert!(body["message"].as_str().unwrap().contains(&says), "{reply}");
        assert!(reply.get("inputRequests").is_none(), "{reply}");
    }
    assert_eq!(lab.sends().len(), before, "nothing sent, not even a read");
    assert_eq!(left(dir.path()), [id]);
    lab.stop().await;
}
