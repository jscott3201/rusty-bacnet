//! An audit log the server can't write (#2969), over stdio against the lab
//! device: a write, confirmed or planned, or a revert, whose `sending`
//! record fails isn't sent and leaves the ledger as it was; one sent whose
//! outcome can't be recorded says so in its result. The records fail
//! through the log's own test seam, on paused time.

use std::path::Path;

use bacnet_tool::safety::audit::testing::{fail_records, write_records};
use bacnet_tool::safety::ledger::{FILE, Ledger};
use bacnet_types::primitives::PropertyValue;
use serde_json::{Value, json};

use super::Lab;
use super::plan::{authorized, plan};
use super::reverts::ours;
use super::schema::check_output;
use super::writes::{answered, call, one, revert, slot, writes};
use crate::policy::ArmMode;

fn file(dir: &Path) -> Vec<u8> {
    std::fs::read(dir.join(FILE)).unwrap()
}

/// `bacnet_write` of `args`, confirmed by the client when it is asked.
async fn confirmed(lab: &mut Lab, args: Value) -> Value {
    let first = call(lab, "bacnet_write", args.clone(), json!({})).await;
    let yes = answered(&first["requestState"], "accept", true);
    call(lab, "bacnet_write", args, yes).await
}

/// The one result of a reply, and whether the reply is an error.
async fn result(lab: &mut Lab, tool: &str, reply: &Value) -> (Value, bool) {
    let body = &reply["structuredContent"];
    check_output(&mut lab.agent, tool, body).await;
    assert_eq!(body["results"].as_array().unwrap().len(), 1, "{body}");
    (body["results"][0].clone(), reply["isError"] == json!(true))
}

/// A write the client confirmed: not recorded first, it is an error naming
/// the audit log, the slot keeps its value, the ledger file is the one
/// before, and only the pre-image was read again. Sent and not recorded, it
/// is a success whose result says why under `audit`.
#[tokio::test(start_paused = true)]
async fn a_confirmed_write_needs_its_audit_record() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    ours(&lab, dir.path(), &[(12, 42.5)]).await;
    let bytes = file(dir.path());

    fail_records(|event| event == "sending");
    let reply = confirmed(&mut lab, one(json!(3), 16)).await;
    write_records();
    let (write, failed) = result(&mut lab, "bacnet_write", &reply).await;
    assert!(failed, "{reply}");
    assert_eq!(reply["structuredContent"]["error"], json!("refused"));
    assert_eq!(write["outcome"]["result"], json!("not-sent"), "{write}");
    assert!(
        write["outcome"].to_string().contains("audit log"),
        "{write}"
    );
    assert_eq!(write["applied"], json!(false));
    assert_eq!(slot(&lab, 16).await, PropertyValue::Null);
    assert_eq!(file(dir.path()), bytes);

    fail_records(|event| event == "write");
    let reply = confirmed(&mut lab, one(json!(3), 16)).await;
    write_records();
    let (write, failed) = result(&mut lab, "bacnet_write", &reply).await;
    assert!(!failed, "{reply}");
    assert_eq!(write["outcome"]["result"], json!("ack"));
    assert!(write["audit"].as_str().unwrap().contains("audit log"));
    assert_eq!(slot(&lab, 16).await, PropertyValue::Real(3.0));
    lab.stop().await;
}

/// A planned write goes with no prompt, so its record is all there is: not
/// recorded first, it isn't sent, whatever the plan allows.
#[tokio::test(start_paused = true)]
async fn a_planned_write_needs_its_audit_record() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = writes(dir.path(), ArmMode::Never);
    policy.writes.plan = Some(authorized(dir.path(), plan(10)).unwrap());
    let mut lab = Lab::start(policy).await;
    lab.agent.initialize().await;
    let before = lab.sends().len();
    fail_records(|event| event == "sending");
    let reply = call(&mut lab, "bacnet_write", one(json!(3), 16), json!({})).await;
    write_records();
    let (write, failed) = result(&mut lab, "bacnet_write", &reply).await;
    assert!(failed, "{reply}");
    assert_eq!(write["outcome"]["result"], json!("not-sent"), "{write}");
    assert_eq!(lab.sends().len() - before, 1, "only the pre-read");
    assert_eq!(slot(&lab, 16).await, PropertyValue::Null);
    assert!(Ledger::open(dir.path()).unwrap().entries().is_empty());
    lab.stop().await;
}

/// A revert is a write: not recorded first, it isn't sent and its entry
/// stays; put back and not recorded, its result says so.
#[tokio::test(start_paused = true)]
async fn a_revert_needs_its_audit_record() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    ours(&lab, dir.path(), &[(12, 42.5)]).await;
    let bytes = file(dir.path());

    fail_records(|event| event == "sending");
    let reply = revert(&mut lab, json!({ "all": true })).await;
    write_records();
    let (undone, failed) = result(&mut lab, "bacnet_revert", &reply).await;
    assert!(failed, "{reply}");
    assert_eq!(undone["outcome"]["result"], json!("not-sent"), "{undone}");
    assert_eq!(slot(&lab, 12).await, PropertyValue::Real(42.5), "kept");
    assert_eq!(file(dir.path()), bytes);

    fail_records(|event| event == "revert");
    let reply = revert(&mut lab, json!({ "all": true })).await;
    write_records();
    let (undone, failed) = result(&mut lab, "bacnet_revert", &reply).await;
    assert!(!failed, "{reply}");
    assert!(undone["audit"].as_str().unwrap().contains("audit log"));
    assert_eq!(slot(&lab, 12).await, PropertyValue::Null, "put back");
    assert!(Ledger::open(dir.path()).unwrap().entries().is_empty());
    lab.stop().await;
}
