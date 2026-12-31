//! A workspace ledger file the server can't trust (#2985), over stdio
//! against the lab device: a revert, a write and the ledger resource each
//! say why, naming the file; nothing is sent or reverted; and the file is
//! left byte for byte. On paused time.

use std::path::Path;

use bacnet_tool::safety::ledger::{FILE, VERSION};
use bacnet_types::primitives::PropertyValue;
use serde_json::{Value, json};

use super::Lab;
use super::reverts::ours;
use super::writes::{answered, audit, call, one, slot, writes};
use crate::policy::ArmMode;

mod unrecordable;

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
    let bytes = spoil(dir.path(), |f| f["version"] = json!(VERSION + 1));
    let before = lab.sends().len();
    let reply = call(
        &mut lab,
        "bacnet_write",
        one(json!(2), 16),
        answered(&first["requestState"], "accept", true),
    )
    .await;
    refused(dir.path(), &reply, &format!("format {}", VERSION + 1));
    assert_eq!(lab.sends().len(), before, "nothing sent");
    assert_eq!(slot(&lab, 16).await, PropertyValue::Null);
    assert_eq!(std::fs::read(dir.path().join(FILE)).unwrap(), bytes);
    lab.stop().await;
}

/// A value shows as its bytes, whatever text the file gives it: an entry
/// that wrote 42.5 at priority 12, which the file says wrote 99, is 42.5
/// in the revert the client is asked to confirm and in the ledger
/// resource.
#[tokio::test(start_paused = true)]
async fn a_value_shows_as_its_bytes_whatever_the_file_says() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    ours(&lab, dir.path(), &[(12, 42.5)]).await;
    spoil(dir.path(), |f| {
        f["entries"][0]["written"]["text"] = json!("99")
    });

    let asked = call(&mut lab, "bacnet_revert", json!({ "all": true }), json!({})).await;
    let message = asked["inputRequests"]["confirm"]["params"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("{asked}"));
    assert!(
        message.contains("\n  before: 42.5\n  after:  NULL\n"),
        "{message}"
    );
    assert!(!message.contains("99"), "{message}");
    let listed = lab.agent.read("bacnet://ledger").await.unwrap();
    assert_eq!(listed["entries"][0]["written"], json!("42.5"), "{listed}");

    // A string value holding an escape and a direction override shows
    // them by their codes (#2993), and with a time that is neither is cut
    // short; the time is cleaned.
    let string = format!("75CD001BE280AE{}", "51".repeat(200));
    spoil(dir.path(), |f| {
        f["entries"][0]["written"]["bytes"] = json!(string);
        f["entries"][0]["at"] = json!(format!("\u{202e}{}", "9".repeat(100)));
    });
    let listed = lab.agent.read("bacnet://ledger").await.unwrap();
    let entry = &listed["entries"][0];
    let written = entry["written"].as_str().unwrap();
    let at = entry["at"].as_str().unwrap();
    assert!(
        written.starts_with(r#"(first 169 of 216 characters) "\u{1b}\u{202e}QQQ"#)
            && written.chars().count() <= 256,
        "{written}"
    );
    assert!(at.chars().count() <= 40, "{at}");
    for text in [written, at] {
        assert!(!text.contains(['\u{1b}', '\u{202e}']), "{text:?}");
    }
    lab.stop().await;
}

/// A refusal carries none of the file: an address of a mebibyte refuses
/// the write in a short message, which is all the audit log keeps too.
#[tokio::test(start_paused = true)]
async fn a_refusal_carries_none_of_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    ours(&lab, dir.path(), &[(12, 42.5)]).await;
    spoil(dir.path(), |f| {
        f["entries"][0]["address"] = json!("x".repeat(1 << 20));
    });
    let reply = call(&mut lab, "bacnet_write", one(json!(3), 16), json!({})).await;
    let message = reply["structuredContent"]["message"].as_str().unwrap();
    assert!(
        message.len() < 1_000 && !message.contains("xxxx"),
        "{message}"
    );
    let audit = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    assert!(audit.len() < 10_000 && !audit.contains("xxxx"));
    lab.stop().await;
}

/// A ledger that can't be read is `ledger-unreadable`; one read and
/// refused is `ledger-refused`.
#[test]
fn an_unreadable_ledger_is_not_called_refused() {
    use bacnet_tool::safety::ledger::Ledger;

    let dir = tempfile::tempdir().unwrap();
    let not_a_directory = dir.path().join("workspace");
    std::fs::write(&not_a_directory, b"").unwrap();
    let error = Ledger::open(&not_a_directory).unwrap_err();
    let json = crate::errors::ToolError::ledger(&error).json();
    assert_eq!(json["reason"], json!("ledger-unreadable"), "{json}");
    std::fs::write(dir.path().join(FILE), b"{").unwrap();
    let error = Ledger::open(dir.path()).unwrap_err();
    let json = crate::errors::ToolError::ledger(&error).json();
    assert_eq!(json["reason"], json!("ledger-refused"), "{json}");

    // Whatever the path holds, the message is cleaned and cut short.
    let path = format!("/w/\u{202e}{}", "d".repeat(3_000));
    let error = bacnet_tool::safety::ledger::OpenError::Unreadable {
        path: path.into(),
        error: "denied".into(),
    };
    let json = crate::errors::ToolError::ledger(&error).json();
    let message = json["message"].as_str().unwrap();
    assert!(message.chars().count() <= 1_000, "{}", message.len());
    assert!(!message.contains('\u{202e}'), "{message:?}");
}
