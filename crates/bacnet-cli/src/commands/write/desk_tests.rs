//! The refusal record a one-shot write makes before any runtime is built
//! (#2979): written on a thread and a runtime of its own, or, when it
//! can't be, the reason, which the refusal carries. And how a value shows
//! in the confirmation (#3002).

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

/// A value is cut to the columns its label leaves of 80, counted as a
/// terminal draws them (two Arabic letters that join take two), so its
/// line never wraps; two values that show alike only once cut so say so.
#[test]
fn a_value_keeps_to_its_line() {
    let text = format!("\"{}\"", "w".repeat(68));
    assert_eq!(shown(&text, 10), text, "70 columns");
    let over = format!("\"{}\"", "w".repeat(69));
    assert_eq!(shown(&over, 10), format!("\"{}…", "w".repeat(68)));
    let arabic = "\u{644}\u{627}".repeat(40);
    assert_eq!(shown(&arabic, 10).chars().count(), 70);
    let wide = "\u{4e2d}".repeat(40);
    assert_eq!(shown(&wide, 10).chars().count(), 35, "34 wide and the mark");
}

/// Two values a zero width joiner apart, which a terminal draws as
/// nothing, are shown alike, so the confirmation says they differ.
#[test]
fn values_a_joiner_apart_differ_unshown() {
    let value = |last: u8, text: &str| bacnet_tool::safety::Stored {
        bytes: vec![last],
        text: text.into(),
    };
    let (plain, joined) = (value(1, "\"Fan 1\""), value(2, "\"Fan\u{200d} 1\""));
    let cut = |text: &str| shown(text, text::WRITE[0].len());
    assert!(text::differs_unshown(&plain, &joined, cut));
    assert!(!text::differs_unshown(&plain, &value(2, "\"Fan 2\""), cut));
}
