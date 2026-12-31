//! Writes over MCP the ledger couldn't record (#3332): refused when they
//! are planned, before the client is asked, or a plan grant used, with
//! nothing sent and each write audited as not sent. On paused time.

use std::path::Path;

use bacnet_tool::safety::ledger::{FILE, MAX_ENTRIES, VERSION};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use serde_json::{Value, json};

use crate::policy::ArmMode;
use crate::tests::plan::{authorized, plan};
use crate::tests::writes::{audit, call, one, writes};
use crate::tests::{LAB, Lab};

/// WriteProperty's service choice.
const WRITE_PROPERTY: u8 = 15;

/// A ledger holding as many changes as it keeps, in `dir`.
fn fill(dir: &Path) {
    let entries: Vec<Value> = (1..=MAX_ENTRIES)
        .map(|id| {
            json!({
                "id": id, "run": "earlier", "at": "2026-12-06T00:00:00.000Z",
                "device": 7, "address": "10.0.0.7:47808",
                "object_type": ObjectType::ANALOG_VALUE.to_raw(), "instance": id,
                "property": PropertyIdentifier::PRESENT_VALUE.to_raw(),
                "priority": 12, "commandable": true, "before": null,
                "written": { "bytes": "4440A00000", "text": "5" },
                "state": "applied", "seq": id,
            })
        })
        .collect();
    let file = json!({ "version": VERSION, "entries": entries });
    std::fs::write(dir.join(FILE), file.to_string()).unwrap();
}

/// `reply` refuses the write for `says` with nothing asked, no write went,
/// and the audit log has it once, as not sent, with what the refusal at
/// the save records of the write.
fn refused(lab: &Lab, dir: &Path, reply: &Value, says: &str) {
    assert!(reply.get("inputRequests").is_none(), "asked: {reply}");
    assert_eq!(reply["isError"], json!(true), "{reply}");
    let body = &reply["structuredContent"];
    assert_eq!(body["reason"], json!("unrecordable"), "{body}");
    let message = body["message"].as_str().unwrap();
    assert!(message.contains(says), "{message}");
    assert!(message.ends_with("; nothing was sent"), "{message}");
    // A confirmed request's service choice follows its two header octets
    // and invoke ID.
    let wrote = |npdu: &[u8]| npdu.get(5) == Some(&WRITE_PROPERTY);
    assert!(!lab.sends().iter().any(|(_, npdu)| wrote(npdu)));
    let records: Vec<Value> = audit(dir)
        .into_iter()
        .filter(|record| record["event"] == "write")
        .collect();
    let [unsent] = records.as_slice() else {
        panic!("{records:?}");
    };
    assert_eq!(unsent["outcome"]["result"], json!("not-sent"), "{unsent}");
    let why = unsent["outcome"]["why"].as_str().unwrap();
    assert!(why.contains(says), "{unsent}");
    for field in ["target", "tier", "service", "front_end", "principal"] {
        assert!(!unsent[field].is_null(), "{field}: {unsent}");
    }
}

/// A write of `property` of AO:1.
fn of(property: &str) -> Value {
    json!({
        "device": LAB,
        "writes": [{ "object": "ao:1", "property": property, "value": 1 }],
    })
}

#[tokio::test(start_paused = true)]
async fn the_client_is_not_asked_for_a_write_the_ledger_cannot_record() {
    let special = "which can't be written";
    let index = json!({
        "device": LAB,
        "writes": [{ "object": "msv:1", "property": "state-text[4294967295]", "value": "\"x\"" }],
    });
    let cases = [
        (of("all"), special, false),
        (of("required"), special, false),
        (of("optional"), special, false),
        (index, "its array index is 4294967295", false),
        (one(json!(42.5), 12), "at most 10000 changes", true),
    ];
    for (args, says, full) in cases {
        let dir = tempfile::tempdir().unwrap();
        if full {
            fill(dir.path());
        }
        let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
        lab.agent.initialize().await;
        let reply = call(&mut lab, "bacnet_write", args, json!({})).await;
        refused(&lab, dir.path(), &reply, says);
        lab.stop().await;
    }
}

/// A plan grant that covers the write approves nothing the ledger can't
/// record, and none of its budget goes: the grant's one write still goes
/// once the ledger has room.
#[tokio::test(start_paused = true)]
async fn a_plan_sends_nothing_the_ledger_cannot_record() {
    let dir = tempfile::tempdir().unwrap();
    fill(dir.path());
    let mut policy = writes(dir.path(), ArmMode::Never);
    policy.writes.plan = authorized(dir.path(), plan(1));
    let mut lab = Lab::start(policy).await;
    let args = one(json!(42.5), 12);
    let reply = call(&mut lab, "bacnet_write", args.clone(), json!({})).await;
    refused(&lab, dir.path(), &reply, "at most 10000 changes");
    std::fs::remove_file(dir.path().join(FILE)).unwrap();
    let reply = call(&mut lab, "bacnet_write", args, json!({})).await;
    assert_eq!(reply["isError"], json!(false), "{reply}");
    lab.stop().await;
}
