//! Each writer's own ledger entries (#2988), over stdio: an agent's revert
//! never puts back what was there before another writer's later write,
//! and an agent's write after another writer's is an entry of its own.
//! Against the lab device, on paused time.

use bacnet_objects::multistate::MultiStateValueObject;
use bacnet_objects::traits::BACnetObject;
use bacnet_tool::safety::desk::{NEWER_FIRST, OVERTAKEN};
use bacnet_tool::safety::ledger::{Ledger, Origin, Place, testing};
use bacnet_tool::safety::{Planned, Stored, run_id};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use serde_json::{Value, json};

use super::reverts::{ours, pv, recorded};
use super::writes::{answered, call, one, revert, slot, writes};
use super::{LAB, Lab};
use crate::policy::ArmMode;

/// The issue's case: the agent writes 42.5 at priority 12, then the
/// person at the TUI writes 60 there (an entry of their own, over the
/// agent's value). The agent's revert, confirmed by its client, is left
/// with nothing sent, naming the person and their entry; the slot keeps
/// the person's 60, and both entries stay. Reverting all of the agent's
/// changes leaves the person's entry alone.
#[tokio::test(start_paused = true)]
async fn an_agents_revert_waits_for_a_persons_later_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    let [id] = ours(&lab, dir.path(), &[(12, 42.5)])
        .await
        .try_into()
        .unwrap();
    let persons = pv(12, 60.0, Some(42.5));
    let theirs = recorded(&lab, dir.path(), &persons, &Origin::tui()).await;
    let before = lab.sends().len();

    for args in [json!({ "entries": [id] }), json!({ "all": true })] {
        let reply = revert(&mut lab, args).await;
        let results = reply["structuredContent"]["results"].as_array().unwrap();
        let [result] = results.as_slice() else {
            panic!("{reply}");
        };
        assert_eq!(result["ledger_id"], json!(id), "{reply}");
        assert_eq!(result["applied"], json!(false), "{reply}");
        let why = result["outcome"]["why"].as_str().unwrap();
        assert!(why.starts_with(OVERTAKEN), "{why}");
        let ledger = Ledger::open(dir.path()).unwrap();
        let entry = ledger.entries().iter().find(|e| e.id == theirs).unwrap();
        let named = format!(
            "the person at the TUI wrote {} at {} after this change (ledger entry {theirs})",
            entry.label(),
            entry.address.as_ref().unwrap()
        );
        assert!(why.contains(&named), "{why}");
    }
    assert_eq!(lab.sends().len(), before, "nothing sent");
    assert_eq!(slot(&lab, 12).await, PropertyValue::Real(60.0), "theirs");
    let ledger = Ledger::open(dir.path()).unwrap();
    let left: Vec<u64> = ledger.entries().iter().map(|e| e.id).collect();
    assert_eq!(left, [id, theirs], "both stay");
    lab.stop().await;
}

/// A slot is its writer's (#2988): one the person at the TUI commanded is
/// another commander's to an agent, so relinquishing it is T2 and refused
/// before anything is asked; the agent's own slot relinquishes at T1, which
/// its client is asked to confirm.
#[tokio::test(start_paused = true)]
async fn relinquishing_the_persons_slot_is_another_commanders() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    recorded(&lab, dir.path(), &pv(12, 60.0, None), &Origin::tui()).await;
    ours(&lab, dir.path(), &[(13, 42.5)]).await;
    let theirs = call(&mut lab, "bacnet_write", one(Value::Null, 12), json!({})).await;
    let reason = &theirs["structuredContent"]["reason"];
    assert_eq!(reason, &json!("needs-verified-approver"), "{theirs}");
    let own = call(&mut lab, "bacnet_write", one(Value::Null, 13), json!({})).await;
    assert_eq!(own["resultType"], json!("input_required"), "{own}");
    assert_eq!(slot(&lab, 12).await, PropertyValue::Real(60.0), "theirs");
    lab.stop().await;
}

/// `call` of `bacnet_write` with `args`, and its retry with the client's
/// yes when it asks; the reply that ends it.
async fn confirmed(lab: &mut Lab, args: Value) -> Value {
    let first = call(lab, "bacnet_write", args.clone(), json!({})).await;
    assert_eq!(first["resultType"], json!("input_required"), "{first}");
    let yes = answered(&first["requestState"], "accept", true);
    call(lab, "bacnet_write", args, yes).await
}

/// The review's case (#2988): the agent's 42.5 at 12, the person's 60
/// over it, then the agent writes there again. The new write is an entry
/// of its own over the person's 60, never a change to the agent's first:
/// the slot stays the person's, so relinquishing it is refused before
/// anything is asked, and a value written there reverts to their 60. The
/// agent's first entry still waits for the person's, naming them.
#[tokio::test(start_paused = true)]
async fn an_agents_write_after_the_persons_is_an_entry_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    let [first] = ours(&lab, dir.path(), &[(12, 42.5)])
        .await
        .try_into()
        .unwrap();
    let persons = pv(12, 60.0, Some(42.5));
    let theirs = recorded(&lab, dir.path(), &persons, &Origin::tui()).await;
    let relinquish = call(&mut lab, "bacnet_write", one(Value::Null, 12), json!({})).await;
    let reason = &relinquish["structuredContent"]["reason"];
    assert_eq!(reason, &json!("needs-verified-approver"), "{relinquish}");
    assert_eq!(slot(&lab, 12).await, PropertyValue::Real(60.0), "theirs");

    let done = confirmed(&mut lab, one(json!(50), 12)).await;
    assert_eq!(slot(&lab, 12).await, PropertyValue::Real(50.0), "{done}");
    let ledger = Ledger::open(dir.path()).unwrap();
    let [.., again] = ledger.entries() else {
        unreachable!()
    };
    assert!(again.by(&Origin::mcp("tester")), "{again:?}");
    let under = again.before.as_ref().map(|b| &b.bytes);
    assert_eq!(under, Some(&persons.value.bytes), "over the person's 60");
    let ids: Vec<u64> = ledger.entries().iter().map(|e| e.id).collect();
    assert_eq!(ids, [first, theirs, again.id], "an entry of its own");

    let reply = revert(&mut lab, json!({ "all": true })).await;
    let results = reply["structuredContent"]["results"].as_array().unwrap();
    let outcome = |id: u64| {
        let found = results.iter().find(|r| r["ledger_id"] == json!(id));
        found.unwrap_or_else(|| panic!("{reply}")).clone()
    };
    assert_eq!(outcome(again.id)["applied"], json!(true), "{reply}");
    let waits = outcome(first);
    assert_eq!(waits["applied"], json!(false), "{reply}");
    let why = waits["outcome"]["why"].as_str().unwrap();
    assert!(why.starts_with(OVERTAKEN), "{why}");
    assert!(why.contains(&format!("(ledger entry {theirs})")), "{why}");
    assert_eq!(slot(&lab, 12).await, PropertyValue::Real(60.0), "theirs");
    lab.stop().await;
}

/// MSV:2, whose State_Text the agent and the person write.
fn msv2() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::MULTI_STATE_VALUE, 2).unwrap()
}

/// `texts` as the device's State_Text, or the element of it, encodes.
fn texts(texts: &[&str]) -> Stored {
    let mut buf = bytes::BytesMut::new();
    for text in texts {
        let value = PropertyValue::CharacterString((*text).into());
        bacnet_encoding::primitives::encode_property_value(&mut buf, &value).unwrap();
    }
    let text = format!("{texts:?}");
    Stored {
        bytes: buf.to_vec(),
        text,
    }
}

/// MSV:2's State_Text written whole or at `index`: `value` over `before`.
fn state_text(index: Option<u32>, value: &[&str], before: &[&str]) -> Planned {
    let mut planned = pv(16, 0.0, None);
    planned.spec.object = msv2();
    planned.spec.property = PropertyIdentifier::STATE_TEXT;
    (planned.spec.index, planned.spec.priority) = (index, None);
    (planned.priority, planned.commandable) = (None, false);
    (planned.value, planned.before) = (texts(value), Some(texts(before)));
    planned
}

/// `item` recorded in the ledger in `dir` as `writer`'s and applied; the
/// device's State_Text then `now`. Its entry's id.
async fn set(
    lab: &Lab,
    dir: &std::path::Path,
    item: &Planned,
    writer: &Origin,
    now: &[&str],
) -> u64 {
    let mut ledger = Ledger::open(dir).unwrap();
    let id = testing::begin(&mut ledger, item, run_id(), "t", Place::default(), writer);
    testing::finish(&mut ledger, id, Some(true), &[]);
    ledger.save().unwrap();
    device_texts(lab, now).await;
    id
}

/// Set MSV:2's State_Text on the device to `now`.
async fn device_texts(lab: &Lab, now: &[&str]) {
    let list = now
        .iter()
        .map(|text| PropertyValue::CharacterString((*text).into()))
        .collect();
    let mut db = lab.server.database().write().await;
    let object = db.get_mut(&msv2()).unwrap();
    let property = PropertyIdentifier::STATE_TEXT;
    object
        .write_property(property, None, PropertyValue::List(list), None)
        .unwrap();
}

/// A batch with an element and the whole of one array is refused before
/// anything is written, in either order (#2988): one ledger entry would
/// take both before the device answered either, so a refusal of one
/// could leave the other applied with no entry.
#[tokio::test(start_paused = true)]
async fn a_batch_with_an_element_and_its_whole_array_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    let element = json!({ "object": "msv:1", "property": "state-text[2]", "value": "\"Q\"" });
    let whole = json!({ "object": "msv:1", "property": "state-text", "value": "\"A\"" });
    let how = "multi-state-value 1 state-text appears as an element and as the whole array";
    for writes in [[&element, &whole], [&whole, &element]] {
        let batch = json!({ "device": LAB, "batch": true, "writes": writes });
        let reply = call(&mut lab, "bacnet_write", batch, json!({})).await;
        assert_eq!(reply["isError"], json!(true), "{reply}");
        let message = reply["structuredContent"]["message"].as_str().unwrap();
        assert!(message.contains(how), "{reply}");
    }
    let ledger = Ledger::open(dir.path()).unwrap();
    assert!(ledger.entries().is_empty(), "nothing recorded");
    lab.stop().await;
}

/// The agent's revert of entry `id` alone, left with nothing sent: why.
async fn left(lab: &mut Lab, id: u64) -> String {
    let reply = revert(lab, json!({ "entries": [id] })).await;
    let result = &reply["structuredContent"]["results"][0];
    assert_eq!(result["applied"], json!(false), "{reply}");
    result["outcome"]["why"].as_str().unwrap().to_string()
}

/// The covered case (#2988): the agent's whole State_Text, then the
/// person's `[1]` over it, then the agent's `[2]`. The agent's whole
/// entry covers `[2]`, but the person's came between, so the write is an
/// entry of its own (before: the agent's own `W2`), not folded into the
/// whole one. Reverted out of order, the whole entry waits for the
/// person's, then (once their revert has put `[1]` back) for the agent's
/// own `[2]`; reverting the agent's newest first then puts the array back
/// as it was before any of them.
#[tokio::test(start_paused = true)]
async fn an_agents_element_write_after_the_persons_is_an_entry_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    let original = ["Off", "Low", "High"];
    let mut msv = MultiStateValueObject::new(2, "Fan Mode", 3).unwrap();
    let list = original
        .iter()
        .map(|t| PropertyValue::CharacterString((*t).into()))
        .collect();
    msv.write_property(
        PropertyIdentifier::STATE_TEXT,
        None,
        PropertyValue::List(list),
        None,
    )
    .unwrap();
    lab.add_object(Box::new(msv)).await;
    let (agent, person) = (Origin::mcp("tester"), Origin::tui());
    let whole = state_text(None, &["W1", "W2", "W3"], &original);
    let whole = set(&lab, dir.path(), &whole, &agent, &["W1", "W2", "W3"]).await;
    let theirs = state_text(Some(1), &["P"], &["W1"]);
    let theirs = set(&lab, dir.path(), &theirs, &person, &["P", "W2", "W3"]).await;

    let element = json!({
        "device": LAB,
        "writes": [{ "object": "msv:2", "property": "state-text[2]", "value": "\"Q\"" }],
    });
    let done = confirmed(&mut lab, element).await;
    assert_eq!(done["isError"], json!(false), "{done}");
    let ledger = Ledger::open(dir.path()).unwrap();
    let [.., own] = ledger.entries() else {
        unreachable!()
    };
    assert!(own.by(&agent) && own.index == Some(2), "{own:?}");
    assert_eq!(
        own.before.as_ref().map(|b| &b.bytes),
        Some(&texts(&["W2"]).bytes)
    );
    let ids: Vec<u64> = ledger.entries().iter().map(|e| e.id).collect();
    assert_eq!(ids, [whole, theirs, own.id], "an entry of its own");

    // The whole entry first, out of order: it waits for the person's.
    let before = lab.sends().len();
    let why = left(&mut lab, whole).await;
    assert!(why.starts_with(OVERTAKEN), "{why}");
    assert!(why.contains(&format!("(ledger entry {theirs})")), "{why}");
    assert!(why.contains("state-text[1] at "), "{why}");

    // The person's revert, as it leaves the ledger and the device.
    let mut ledger = Ledger::open(dir.path()).unwrap();
    testing::finish(&mut ledger, theirs, Some(false), &[]);
    ledger.save().unwrap();
    device_texts(&lab, &["W1", "Q", "W3"]).await;
    // Still out of order: the agent's own `[2]` comes first.
    let why = left(&mut lab, whole).await;
    assert!(why.starts_with(NEWER_FIRST), "{why}");
    let named = format!("ledger entry {}, {} at ", own.id, own.label());
    assert!(why.contains(&named), "{why}");
    assert_eq!(lab.sends().len(), before, "nothing sent");

    let reply = revert(&mut lab, json!({ "all": true })).await;
    let results = reply["structuredContent"]["results"].as_array().unwrap();
    let applied: Vec<(u64, bool)> = results
        .iter()
        .map(|r| {
            (
                r["ledger_id"].as_u64().unwrap(),
                r["applied"] == json!(true),
            )
        })
        .collect();
    assert_eq!(applied, [(own.id, true), (whole, true)], "{reply}");
    let db = lab.server.database().read().await;
    let now = db.get(&msv2()).unwrap();
    let now = now
        .read_property(PropertyIdentifier::STATE_TEXT, None)
        .unwrap();
    let list = original
        .iter()
        .map(|t| PropertyValue::CharacterString((*t).into()))
        .collect();
    assert_eq!(now, PropertyValue::List(list), "as it was");
    drop(db);
    assert!(Ledger::open(dir.path()).unwrap().entries().is_empty());
    lab.stop().await;
}
