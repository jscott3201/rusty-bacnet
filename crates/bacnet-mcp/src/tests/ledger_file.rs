//! A workspace ledger file the server can't trust (#2985), over stdio
//! against the lab device: a revert, a write and the ledger resource each
//! say why, naming the file; nothing is sent or reverted; and the file is
//! left byte for byte. On paused time.

use std::path::Path;

use bacnet_tool::safety::ledger::FILE;
use bacnet_types::primitives::PropertyValue;
use serde_json::{Value, json};

use super::Lab;
use super::reverts::ours;
use super::writes::{answered, audit, call, one, slot, writes};
use crate::policy::ArmMode;

/// Spoil the ledger in `dir` with `edit` on its JSON; the bytes left.
fn spoil(dir: &Path, edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let path = dir.join(FILE);
    let mut file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    edit(&mut file);
    let bytes = file.to_string().into_bytes();
    std::fs::write(&path, &bytes).unwrap();
    bytes
}

/// The refusal a call's reply carries, checked to name the file and why.
fn refused(dir: &Path, reply: &Value, why: &str) {
    assert_eq!(reply["isError"], json!(true), "{reply}");
    let body = &reply["structuredContent"];
    assert_eq!(body["reason"], json!("ledger-refused"), "{body}");
    let message = body["message"].as_str().unwrap();
    let path = dir.join(FILE).display().to_string();
    assert!(
        message.contains(&path) && message.contains(why),
        "{message}"
    );
}

/// An entry of this agent's at priority 12, then the file spoiled (the
/// entry's priority made 17): revert all is refused before anything is
/// read or sent, and the slot keeps the value; a write is refused before
/// its preview, and audited; the ledger resource lists nothing and says
/// why; the file is as it was spoiled.
#[tokio::test(start_paused = true)]
async fn nothing_is_reverted_or_written_against_a_refused_ledger() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    ours(&lab, dir.path(), &[(12, 42.5)]).await;
    let bytes = spoil(dir.path(), |f| f["entries"][0]["priority"] = json!(17));
    let before = lab.sends().len();

    let all = call(&mut lab, "bacnet_revert", json!({ "all": true }), json!({})).await;
    assert!(all.get("inputRequests").is_none(), "nothing asked: {all}");
    refused(dir.path(), &all, "priority is outside 1 to 16");
    let write = call(&mut lab, "bacnet_write", one(json!(3), 16), json!({})).await;
    assert!(
        write.get("inputRequests").is_none(),
        "nothing asked: {write}"
    );
    refused(dir.path(), &write, "priority is outside 1 to 16");
    assert_eq!(lab.sends().len(), before, "nothing sent, not even a read");
    assert_eq!(slot(&lab, 12).await, PropertyValue::Real(42.5), "kept");
    assert_eq!(slot(&lab, 16).await, PropertyValue::Null);
    let audited = audit(dir.path());
    let last = audited.last().unwrap();
    assert_eq!(last["event"], json!("write"), "{last}");
    assert_eq!(last["outcome"]["why"]["reason"], json!("ledger-refused"));

    let listed = lab.agent.read("bacnet://ledger").await.unwrap();
    assert_eq!(listed["entries"], json!([]), "{listed}");
    assert_eq!(listed["refused"]["reason"], json!("ledger-refused"));
    assert_eq!(std::fs::read(dir.path().join(FILE)).unwrap(), bytes);
    lab.stop().await;
}

/// A ledger spoiled between a write's preview and its confirmed retry (a
/// later release's file, say) is refused under the workspace's lock, as
/// the ledger's fault rather than a held workspace, with nothing sent.
#[tokio::test(start_paused = true)]
async fn a_ledger_spoiled_before_the_retry_refuses_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    ours(&lab, dir.path(), &[(12, 42.5)]).await;
    let first = call(&mut lab, "bacnet_write", one(json!(2), 16), json!({})).await;
    assert_eq!(first["resultType"], json!("input_required"), "{first}");
    let bytes = spoil(dir.path(), |f| f["version"] = json!(2));
    let before = lab.sends().len();
    let reply = call(
        &mut lab,
        "bacnet_write",
        one(json!(2), 16),
        answered(&first["requestState"], "accept", true),
    )
    .await;
    refused(dir.path(), &reply, "format 2");
    assert_eq!(lab.sends().len(), before, "nothing sent");
    assert_eq!(slot(&lab, 16).await, PropertyValue::Null);
    assert_eq!(std::fs::read(dir.path().join(FILE)).unwrap(), bytes);
    lab.stop().await;
}
