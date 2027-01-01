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
use bacnet_tool::safety::ledger::{Ledger, Origin, testing};
use bacnet_tool::safety::{Effect, Gate, Occupancy, Planned, Stored, Tier, WriteSpec, run_id};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use serde_json::{Value, json};

use super::cert_files::{add_port, file_size};
use super::plan::{authorized, plan};
use super::writes::{answered, audit, call, meta, one, revert, slot, writes};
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

/// The table is a floor at any priority (#2973): a Lighting Output's
/// Present_Value, off the allow-list, goes at 16 on a device that shows a
/// Priority_Array for it, and is T3 over MCP, so the client can't confirm
/// it; the refusal gives the table's reason, and nothing is written.
#[tokio::test(start_paused = true)]
async fn an_unlisted_present_value_at_16_is_t3_over_mcp() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    let light = bacnet_objects::lighting::LightingOutputObject::new(1, "Hall").unwrap();
    lab.add_object(Box::new(light)).await;
    let args = json!({ "device": LAB, "writes": [{
        "object": "lighting-output:1", "property": "present-value", "value": 50, "priority": 16
    }] });
    let reply = call(&mut lab, "bacnet_write", args, json!({})).await;
    let (reason, message) = refusal(&reply);
    assert_eq!(reason, "needs-verified-approver", "{reply}");
    assert!(
        message.contains("a T3 change") && message.contains("allow-list"),
        "{message}"
    );
    let oid = ObjectIdentifier::new(ObjectType::LIGHTING_OUTPUT, 1).unwrap();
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
        person_only: None,
    };
    let mut ledger = Ledger::open(dir).unwrap();
    let place = bacnet_tool::safety::ledger::Place::default();
    let id = testing::begin(
        &mut ledger,
        &item,
        run_id(),
        "t",
        place,
        &Origin::mcp("tester"),
    );
    ledger.save().unwrap();
    id
}

/// An entry a release before #2973 wrote for the strongest group isn't put
/// back by an agent either, since reverting it would be a write to it.
/// Reverting all of this principal's entries skips it, audits and reports
/// it, and puts the others back: done, 1 reverted and 1 left for a person,
/// not a failure. The entry stays in the ledger, and a second revert with
/// only it left is no error either.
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

    let reply = revert(&mut lab, json!({ "all": true })).await;
    assert_eq!(reply["isError"], json!(false), "{reply}");
    let body = &reply["structuredContent"];
    assert_eq!(
        (&body["reverted"], &body["left_for_a_person"]),
        (&json!(1), &json!(1))
    );
    let [put_back] = body["results"].as_array().unwrap().as_slice() else {
        panic!("{body}");
    };
    assert_eq!(put_back["applied"], json!(true), "{put_back}");
    let [skipped] = body["skipped"].as_array().unwrap().as_slice() else {
        panic!("{body}");
    };
    assert_eq!(skipped["ledger_id"], json!(held), "{skipped}");
    let why = skipped["why"].as_str().unwrap();
    assert!(
        why.contains("not reverted over MCP; a person reverts it from the bacnet TUI"),
        "{why}"
    );
    points_only_at_the_tui(why);
    assert_eq!(slot(&lab, 12).await, PropertyValue::Null, "the pre-image");
    let ledger = Ledger::open(dir.path()).unwrap();
    let kept: Vec<u64> = ledger.entries().iter().map(|e| e.id).collect();
    assert_eq!(kept, [held], "left for a person, in the ledger");
    let audited = audit(dir.path())
        .into_iter()
        .filter(|r| r["event"] == "revert" && r["outcome"]["result"] == "skipped")
        .collect::<Vec<_>>();
    let [record] = audited.as_slice() else {
        panic!("{audited:?}");
    };
    assert_eq!(record["ledger_id"], json!(held), "{record}");
    assert!(
        record["outcome"]["why"]
            .as_str()
            .unwrap()
            .contains("not reverted over MCP")
    );

    let again = revert(&mut lab, json!({ "all": true })).await;
    assert_eq!(
        again["isError"],
        json!(false),
        "only a skipped entry: {again}"
    );
    let body = &again["structuredContent"];
    assert_eq!(
        (&body["reverted"], &body["left_for_a_person"]),
        (&json!(0), &json!(1))
    );
    assert_eq!(body["left"], json!(1), "{body}");
    lab.stop().await;
}

/// A plan grant never covers a property whose value is itself a priority
/// (#2973): one with priorities 8 to 16 that names priority-for-writing
/// would otherwise let an agent set a Schedule's to 1. The refusal says
/// why, and nothing is written.
#[tokio::test(start_paused = true)]
async fn a_plan_never_covers_priority_for_writing() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = writes(dir.path(), ArmMode::Never);
    let mut grant = plan(10);
    grant.properties = vec![PropertyIdentifier::PRIORITY_FOR_WRITING];
    policy.writes.plan = authorized(dir.path(), grant);
    let mut lab = Lab::start(policy).await;
    let schedule = ScheduleObject::new(1, "Occupancy", PropertyValue::Real(20.0)).unwrap();
    lab.add_object(Box::new(schedule)).await;
    let oid = ObjectIdentifier::new(ObjectType::SCHEDULE, 1).unwrap();
    let read = |db: &bacnet_objects::database::ObjectDatabase| {
        let schedule = db.get(&oid).unwrap();
        schedule.read_property(PropertyIdentifier::PRIORITY_FOR_WRITING, None)
    };
    let before = read(&*lab.server.database().read().await);
    let write = unprioritized("schedule:1", "priority-for-writing", json!(1));
    let reply = call(&mut lab, "bacnet_write", write, json!({})).await;
    let (reason, message) = refusal(&reply);
    assert_eq!(reason, "outside-plan", "{reply}");
    assert!(
        message.contains("itself a priority") && message.contains("bacnet TUI"),
        "{message}"
    );
    let after = read(&*lab.server.database().read().await);
    assert_eq!(after.unwrap(), before.unwrap(), "nothing written");
    lab.stop().await;
}

/// A BACnet/SC port's certificate steps stay outside MCP (#2852, design
/// note §8): VALIDATE_CHANGES to a Network Port's Command is refused as
/// for a person only, with a plan grant that names Command and nothing
/// sent. `bacnet_write` reaches a File's File_Size, a stage's first step,
/// which empties a certificate File: to a File the device's BACnet/SC port
/// names it is refused as for a person only too (#3117), with a plan grant
/// that names File_Size, and the File keeps its data. To another File it
/// stays outside the plan, since its tier comes from the File's type,
/// which a plan can't name. No tool sends AtomicWriteFile or
/// ReinitializeDevice, so neither a certificate nor an activation can go:
/// the tools are these, and a new one is checked against this first.
#[tokio::test(start_paused = true)]
async fn a_bacnet_sc_port_s_certificate_steps_stay_outside_mcp() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = writes(dir.path(), ArmMode::Elicit);
    let mut grant = plan(10);
    grant.properties = vec![PropertyIdentifier::COMMAND, PropertyIdentifier::FILE_SIZE];
    policy.writes.plan = authorized(dir.path(), grant);
    let mut lab = Lab::start_r24(policy).await;
    add_port(&lab).await;
    let before = lab.sends().len();
    let validate = unprioritized("network-port:2", "command", json!(9));
    let reply = call(&mut lab, "bacnet_write", validate, json!({})).await;
    assert_eq!(refusal(&reply).0, "person-only", "{reply}");
    assert_eq!(lab.sends().len(), before, "nothing sent, not even a read");

    let emptied = unprioritized("file:5", "file-size", json!(0));
    let reply = call(&mut lab, "bacnet_write", emptied, json!({})).await;
    let (reason, message) = refusal(&reply);
    assert_eq!(reason, "person-only", "{reply}");
    assert!(message.contains("certificate"), "{message}");
    points_only_at_the_tui(&message);
    let unnamed = unprioritized("file:8", "file-size", json!(0));
    let reply = call(&mut lab, "bacnet_write", unnamed, json!({})).await;
    let (reason, message) = refusal(&reply);
    assert_eq!(reason, "outside-plan", "{reply}");
    assert!(message.contains("not object types"), "{message}");
    for instance in [5, 8] {
        let size = file_size(&lab, instance).await;
        assert_eq!(size, PropertyValue::Unsigned(27), "nothing written");
    }

    let tools = lab
        .agent
        .request("tools/list", json!({ "_meta": meta() }))
        .await;
    let mut names: Vec<&str> = (tools["result"]["tools"].as_array().unwrap().iter())
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "bacnet_alarms",
            "bacnet_decode",
            "bacnet_describe_device",
            "bacnet_discover",
            "bacnet_export_223",
            "bacnet_find_object",
            "bacnet_inventory",
            "bacnet_list_objects",
            "bacnet_network_map",
            "bacnet_read",
            "bacnet_read_log_records",
            "bacnet_read_trend",
            "bacnet_revert",
            "bacnet_watch",
            "bacnet_write",
        ]
    );
    lab.stop().await;
}
