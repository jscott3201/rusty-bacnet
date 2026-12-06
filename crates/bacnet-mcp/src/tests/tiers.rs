//! Writes with no priority over MCP take their tier from the object type
//! and property (#2973): the strongest group is refused before anything is
//! read, a write off the allow-list is T3 (so the client can't confirm
//! it), a plain value stays T1, and a plan grant covers a raised write only
//! where its property names do. All on paused time.

use bacnet_objects::command::CommandObject;
use bacnet_objects::schedule::ScheduleObject;
use bacnet_tool::safety::ledger::{Ledger, Origin};
use bacnet_tool::safety::{Effect, Gate, Occupancy, Planned, Stored, Tier, WriteSpec, run_id};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use serde_json::{Value, json};

use super::plan::{authorized, plan};
use super::writes::{audit, call, writes};
use super::{LAB, LAB_MAC, Lab};
use crate::policy::ArmMode;

/// One write with no priority of `property` of `object`.
fn unprioritized(object: &str, property: &str, value: Value) -> Value {
    json!({ "device": LAB, "writes": [
        { "object": object, "property": property, "value": value }] })
}

/// The refusal's reason and message.
fn refusal(reply: &Value) -> (String, String) {
    let body = &reply["structuredContent"];
    let text = |key: &str| body[key].as_str().unwrap_or_default().to_string();
    (text("reason"), text("message"))
}

/// A Command object's Present_Value, Program_Change and a Network Port's
/// Command are never sent by an agent: refused before any read, with a
/// plan grant that lists them or without one, at a priority or not, and
/// each refusal recorded.
#[tokio::test(start_paused = true)]
async fn the_strongest_group_is_never_sent_over_mcp() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = writes(dir.path(), ArmMode::Elicit);
    let mut grant = plan(10);
    grant.properties = vec![
        PropertyIdentifier::PRESENT_VALUE,
        PropertyIdentifier::PROGRAM_CHANGE,
        PropertyIdentifier::COMMAND,
    ];
    policy.writes.plan = authorized(dir.path(), grant);
    let mut lab = Lab::start(policy).await;
    lab.add_object(Box::new(CommandObject::new(1, "Night Mode").unwrap()))
        .await;
    let before = lab.sends().len();
    let targets = [
        unprioritized("command:1", "present-value", json!(1)),
        unprioritized("program:1", "program-change", json!(1)),
        unprioritized("network-port:1", "command", json!(1)),
        // By number, at a priority the plan covers.
        json!({ "device": LAB, "writes": [
            { "object": "command:1", "property": "85", "value": 1, "priority": 12 }] }),
    ];
    for args in targets {
        let reply = call(&mut lab, "bacnet_write", args, json!({})).await;
        let (reason, message) = refusal(&reply);
        assert_eq!(reason, "person-only", "{reply}");
        assert!(message.contains("bacnet TUI"), "{message}");
        assert!(reply.get("inputRequests").is_none(), "{reply}");
    }
    assert_eq!(lab.sends().len(), before, "nothing sent, not even a read");
    let refused = audit(dir.path())
        .into_iter()
        .filter(|r| r["outcome"]["why"]["reason"] == "person-only")
        .count();
    assert_eq!(refused, 4, "each refusal recorded");
    lab.stop().await;
}

/// Over MCP a write with no priority off the allow-list is T3: the
/// client's confirmation can't approve Out_Of_Service (T2 to a person) or
/// an alarm limit, and the refusal says why; a plain value with no
/// priority is still T1, and the client is asked.
#[tokio::test(start_paused = true)]
async fn a_write_with_no_priority_off_the_allow_list_is_t3_over_mcp() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    let raised = [
        (
            "out-of-service",
            json!(true),
            "over MCP a write with no priority",
        ),
        ("high-limit", json!(90), "alarms and events"),
    ];
    for (property, value, why) in raised {
        let args = unprioritized("ao:1", property, value);
        let reply = call(&mut lab, "bacnet_write", args, json!({})).await;
        let (reason, message) = refusal(&reply);
        assert_eq!(reason, "needs-verified-approver", "{reply}");
        assert!(
            message.contains("a T3 change") && message.contains(why),
            "{message}"
        );
        assert!(reply.get("inputRequests").is_none(), "{reply}");
    }
    let tiers: Vec<Value> = audit(dir.path())
        .into_iter()
        .filter(|r| r["outcome"]["why"]["reason"] == "needs-verified-approver")
        .map(|r| r["tier"].clone())
        .collect();
    assert_eq!(tiers, [json!("T3"), json!("T3")], "recorded at T3");
    let plain = unprioritized("ai:1", "present-value", json!(70));
    let reply = call(&mut lab, "bacnet_write", plain, json!({})).await;
    assert_eq!(reply["resultType"], json!("input_required"), "{reply}");
    lab.stop().await;
}

/// A plan grant names properties, not object types: its present-value
/// covers a plain value with no priority, never a Schedule's; a raised
/// property it doesn't list is outside it; one it lists (Out_Of_Service)
/// is sent without a prompt and recorded at T3.
#[tokio::test(start_paused = true)]
async fn a_plan_covers_a_raised_write_only_where_it_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = writes(dir.path(), ArmMode::Never);
    let mut grant = plan(10);
    grant.properties = vec![
        PropertyIdentifier::PRESENT_VALUE,
        PropertyIdentifier::OUT_OF_SERVICE,
    ];
    policy.writes.plan = authorized(dir.path(), grant);
    let mut lab = Lab::start(policy).await;
    let schedule = ScheduleObject::new(1, "Occupancy", PropertyValue::Real(20.0)).unwrap();
    lab.add_object(Box::new(schedule)).await;
    let write = unprioritized("schedule:1", "present-value", json!(25));
    let reply = call(&mut lab, "bacnet_write", write, json!({})).await;
    let (reason, message) = refusal(&reply);
    assert_eq!(reason, "outside-plan", "{reply}");
    assert!(
        message.contains("input, output and value object types only"),
        "{message}"
    );
    let oid = ObjectIdentifier::new(ObjectType::SCHEDULE, 1).unwrap();
    let value = {
        let db = lab.server.database().read().await;
        let schedule = db.get(&oid).unwrap();
        schedule.read_property(PropertyIdentifier::PRESENT_VALUE, None)
    };
    assert_eq!(value.unwrap(), PropertyValue::Real(20.0), "nothing written");
    let limit = unprioritized("ao:1", "high-limit", json!(90));
    let reply = call(&mut lab, "bacnet_write", limit, json!({})).await;
    assert_eq!(refusal(&reply).0, "outside-plan", "{reply}");
    let named = unprioritized("ao:1", "out-of-service", json!(true));
    let reply = call(&mut lab, "bacnet_write", named, json!({})).await;
    assert_eq!(reply["isError"], json!(false), "{reply}");
    let body = &reply["structuredContent"];
    assert_eq!(body["approval"]["confirmed_via"], json!("plan"), "{body}");
    let records = audit(dir.path());
    let sent = records
        .iter()
        .find(|r| r["event"] == "write" && r["outcome"]["result"] == "ack")
        .unwrap();
    assert_eq!(sent["tier"], json!("T3"), "{sent}");
    lab.stop().await;
}

/// An entry a release before #2973 wrote for the strongest group isn't put
/// back by an agent either: reverting it would be a write to it.
#[tokio::test(start_paused = true)]
async fn an_old_entry_for_the_strongest_group_is_not_reverted_over_mcp() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    let item = Planned {
        spec: WriteSpec {
            address: bacnet_ops::DeviceAddress::local(&LAB_MAC).unwrap(),
            device: LAB,
            object: ObjectIdentifier::new(ObjectType::COMMAND, 1).unwrap(),
            property: PropertyIdentifier::PRESENT_VALUE,
            index: None,
            value: Some("2".into()),
            priority: None,
        },
        priority: None,
        value: Stored {
            bytes: vec![0x21, 0x02],
            text: "2".into(),
        },
        commandable: false,
        before: Some(Stored {
            bytes: vec![0x21, 0x01],
            text: "1".into(),
        }),
        occupancy: Occupancy::NotCommandable,
        effect: Effect::NotPresentValue,
        out_of_service: None,
        notes: Vec::new(),
        gate: Gate::Allowed(Tier::T1),
        why: None,
    };
    let mut ledger = Ledger::open(dir.path())
        .unwrap()
        .written_by(Origin::mcp("tester"));
    let place = bacnet_tool::safety::ledger::Place::default();
    let id = ledger.begin(&item, run_id(), "t", place);
    ledger.save().unwrap();
    drop(ledger);
    let before = lab.sends().len();
    let args = json!({ "entries": [id] });
    let reply = call(&mut lab, "bacnet_revert", args, json!({})).await;
    assert_eq!(refusal(&reply).0, "person-only", "{reply}");
    assert_eq!(lab.sends().len(), before, "nothing sent");
    lab.stop().await;
}
