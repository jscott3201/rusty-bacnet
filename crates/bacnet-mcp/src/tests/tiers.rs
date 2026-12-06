//! Writes over MCP take their tier from the object type and property
//! (#2973): the strongest group is refused before anything is looked up or
//! read, a write off the allow-list with no priority, or one in the named
//! group at any priority, is T3 (so the client can't confirm it), a plain
//! value stays T1, and a plan grant covers a raised write only where its
//! property names do and the object type doesn't decide the tier. All on
//! paused time.

use bacnet_objects::access_control::AccessDoorObject;
use bacnet_objects::command::CommandObject;
use bacnet_objects::schedule::ScheduleObject;
use bacnet_tool::safety::ledger::{Ledger, Origin};
use bacnet_tool::safety::{Effect, Gate, Occupancy, Planned, Stored, Tier, WriteSpec, run_id};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use serde_json::{Value, json};

use super::plan::{authorized, plan};
use super::writes::{answered, audit, call, meta, one, slot, writes};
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

/// What an agent is told points it at the bacnet TUI, and at no other
/// way to send what the server refuses (#2973).
fn points_only_at_the_tui(text: &str) {
    assert!(
        !text.contains("--allow-write") && !text.contains("CLI"),
        "{text}"
    );
}

/// A Command object's Present_Value, Program_Change and a Network Port's
/// Command are never sent by an agent: refused before the device is
/// looked up or anything read, with a plan grant that lists them or
/// without one, at a priority or not, and each refusal recorded. The
/// refusal names the bacnet TUI and no other way.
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
        // To a device nobody has heard of: refused before it is looked for.
        json!({ "device": 4_000_000, "writes": [
            { "object": "command:1", "property": "present-value", "value": 1 }] }),
    ];
    for args in targets {
        let reply = call(&mut lab, "bacnet_write", args, json!({})).await;
        let (reason, message) = refusal(&reply);
        assert_eq!(reason, "person-only", "{reply}");
        assert!(message.contains("bacnet TUI"), "{message}");
        points_only_at_the_tui(&message);
        assert!(reply.get("inputRequests").is_none(), "{reply}");
    }
    assert_eq!(lab.sends().len(), before, "nothing sent, not even a read");
    let refused = audit(dir.path())
        .into_iter()
        .filter(|r| r["outcome"]["why"]["reason"] == "person-only")
        .count();
    assert_eq!(refused, 5, "each refusal recorded");
    let tools = lab
        .agent
        .request("tools/list", json!({ "_meta": meta() }))
        .await;
    let mut checked = 0;
    for tool in tools["result"]["tools"].as_array().unwrap() {
        if matches!(
            tool["name"].as_str(),
            Some("bacnet_write" | "bacnet_revert")
        ) {
            points_only_at_the_tui(tool["description"].as_str().unwrap());
            checked += 1;
        }
    }
    assert_eq!(checked, 2, "both write tools listed: {tools}");
    lab.stop().await;
}

/// Over MCP a write with no priority off the allow-list is T3: the
/// client's confirmation can't approve Out_Of_Service (T2 to a person) or
/// an alarm limit, and the refusal gives the table's reason; a plain value
/// with no priority is still T1, and the client is asked.
#[tokio::test(start_paused = true)]
async fn a_write_with_no_priority_off_the_allow_list_is_t3_over_mcp() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    let raised = [
        ("out-of-service", json!(true), "Out_Of_Service cuts"),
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

/// An Access Door's Present_Value, at priority 16 or with none.
fn door_writes() -> [Value; 2] {
    [
        unprioritized("access-door:1", "present-value", json!(1)),
        json!({ "device": LAB, "writes": [{
            "object": "access-door:1", "property": "present-value", "value": 1, "priority": 16
        }] }),
    ]
}

/// The named group holds T3 at any priority (#2973): an Access Door shows
/// a Priority_Array, and its Present_Value is still T3 over MCP with no
/// priority and at 16, so the client can't confirm it; a plan whose
/// present-value spans 16 doesn't cover it, since its tier comes from the
/// object type; nothing is written.
#[tokio::test(start_paused = true)]
async fn an_access_doors_present_value_is_t3_at_any_priority() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    let door = AccessDoorObject::new(1, "Front door").unwrap();
    lab.add_object(Box::new(door)).await;
    for args in door_writes() {
        let reply = call(&mut lab, "bacnet_write", args, json!({})).await;
        let (reason, message) = refusal(&reply);
        assert_eq!(reason, "needs-verified-approver", "{reply}");
        assert!(
            message.contains("a T3 change") && message.contains("access control"),
            "{message}"
        );
    }
    lab.stop().await;

    let dir = tempfile::tempdir().unwrap();
    let mut policy = writes(dir.path(), ArmMode::Never);
    policy.writes.plan = authorized(dir.path(), plan(10));
    let mut lab = Lab::start(policy).await;
    let door = AccessDoorObject::new(1, "Front door").unwrap();
    lab.add_object(Box::new(door)).await;
    for args in door_writes() {
        let reply = call(&mut lab, "bacnet_write", args, json!({})).await;
        let (reason, message) = refusal(&reply);
        assert_eq!(reason, "outside-plan", "{reply}");
        assert!(message.contains("not object types"), "{message}");
    }
    let oid = ObjectIdentifier::new(ObjectType::ACCESS_DOOR, 1).unwrap();
    let slot = {
        let db = lab.server.database().read().await;
        db.get(&oid)
            .unwrap()
            .read_property(PropertyIdentifier::PRIORITY_ARRAY, Some(16))
    };
    assert_eq!(slot.unwrap(), PropertyValue::Null, "nothing written");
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
        message.contains("names properties, not object types"),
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

/// A ledger entry for Command:1's Present_Value, written with no priority,
/// as a release before #2973 could have made it.
fn old_command_entry(dir: &std::path::Path) -> u64 {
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
    let mut ledger = Ledger::open(dir).unwrap().written_by(Origin::mcp("tester"));
    let place = bacnet_tool::safety::ledger::Place::default();
    let id = ledger.begin(&item, run_id(), "t", place);
    ledger.save().unwrap();
    id
}

/// An entry a release before #2973 wrote for the strongest group isn't put
/// back by an agent either, since reverting it would be a write to it;
/// reverting all of this principal's entries skips it, reports why, and
/// puts the others back.
#[tokio::test(start_paused = true)]
async fn an_old_entry_for_the_strongest_group_is_skipped_by_a_revert() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    let first = call(&mut lab, "bacnet_write", one(json!(42.5), 12), json!({})).await;
    let state = first["requestState"].clone();
    let confirmed = answered(&state, "accept", true);
    let done = call(&mut lab, "bacnet_write", one(json!(42.5), 12), confirmed).await;
    assert_eq!(done["isError"], json!(false), "{done}");
    let held = old_command_entry(dir.path());

    let reply = call(&mut lab, "bacnet_revert", json!({ "all": true }), json!({})).await;
    let body = &reply["structuredContent"];
    assert_eq!(body["error"], json!("failed"), "not every entry: {reply}");
    let results = body["results"].as_array().unwrap();
    assert_eq!(results.len(), 2, "{body}");
    let skipped = results.iter().find(|r| r["ledger_id"] == held).unwrap();
    assert_eq!(skipped["outcome"]["result"], json!("not-sent"), "{skipped}");
    let why = skipped["outcome"]["why"].as_str().unwrap();
    assert!(
        why.contains("not sent over MCP") && why.contains("bacnet TUI"),
        "{why}"
    );
    points_only_at_the_tui(why);
    let put_back = results.iter().find(|r| r["ledger_id"] != held).unwrap();
    assert_eq!(put_back["applied"], json!(true), "{put_back}");
    assert_eq!(slot(&lab, 12).await, PropertyValue::Null, "the pre-image");
    lab.stop().await;
}
