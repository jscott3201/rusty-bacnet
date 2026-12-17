//! The refusal record a one-shot write makes before any runtime is built
//! (#2979): written on a thread and a runtime of its own, or, when it
//! can't be, the reason, which the refusal carries.

use super::*;

fn caller() -> OneShot {
    OneShot {
        command: "write",
        dangerous: false,
        person: false,
        certs: Box::default(),
    }
}

fn context() -> Context {
    Context {
        profile: Some("lab".into()),
        transport: "BIP",
        local: "127.0.0.1:47808".into(),
    }
}

/// With an audit log the record is written as the CLI's; without one (no
/// workspace here) the reason comes back.
#[test]
fn a_refusal_is_recorded_before_any_runtime_or_says_why_not() {
    let dir = tempfile::tempdir().unwrap();
    let desk = Desk::open(Some(dir.path()), context(), Origin::cli("ops"));
    recorded_now(desk, caller(), json!({ "outcome": "refused" })).unwrap();
    let audit = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    let record: Value = serde_json::from_str(audit.trim()).unwrap();
    assert_eq!(
        (&record["event"], &record["front_end"], &record["command"]),
        (&json!("write"), &json!("cli"), &json!("write")),
        "{record}"
    );
    let no_log = Desk::open(None, context(), Origin::cli("ops"));
    let why = recorded_now(no_log, caller(), json!({})).unwrap_err();
    assert!(why.contains("no audit log is open"), "{why}");
}
