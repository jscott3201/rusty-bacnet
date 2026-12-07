//! What a ledger file may say of its writers (#2988): who an entry's
//! writer is, and which entries one writer may hold for one target.

use serde_json::{Value, json};

use super::load_tests::{fault, refused, saved};
use super::*;

/// `file` loaded.
fn loads(file: &Value) -> Ledger {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(super::load_tests::file(dir.path()), file.to_string()).unwrap();
    Ledger::open(dir.path()).expect("loads")
}

/// A copy of `entry` as entry `id`, written `id`th, by `front_end` and
/// `principal`.
fn by(entry: &Value, id: u64, front_end: &str, principal: Option<&str>) -> Value {
    let mut entry = entry.clone();
    entry["id"] = json!(id);
    entry["seq"] = json!(id);
    entry["front_end"] = json!(front_end);
    match principal {
        Some(principal) => entry["principal"] = json!(principal),
        None => {
            entry.as_object_mut().unwrap().remove("principal");
        }
    }
    entry
}

/// A writer no release writes as is refused: the TUI with a principal,
/// MCP without one or with an empty one, and a principal or front end
/// name that is empty, over 256 bytes or holds a control character. A
/// later release's front end loads, its entries nobody's.
#[test]
fn a_writer_no_release_writes_as_is_refused() {
    let long = "a".repeat(257);
    for (front_end, principal) in [
        ("tui", Some("someone")),
        ("mcp", None),
        ("mcp", Some("")),
        ("mcp", Some("ops\u{7}")),
        ("mcp", Some("ops\nx")),
        ("mcp", Some(long.as_str())),
        ("", None),
        ("later\u{1b}", Some("agent")),
    ] {
        let why = fault(|entry| *entry = by(entry, 1, front_end, principal));
        assert!(
            matches!(why, Fault::Writer(_)),
            "{front_end:?} {principal:?}: {why:?}"
        );
        assert!(
            why.to_string().starts_with("its writer can't be: "),
            "{why}"
        );
    }
    let most = "a".repeat(256);
    for (front_end, principal) in [
        ("mcp", Some(most.as_str())),
        ("mcp", Some("ops ünïcode")),
        ("later", Some("agent")),
        ("later", None),
    ] {
        let mut file = saved();
        file["entries"][0] = by(&file["entries"][0], 1, front_end, principal);
        let ledger = loads(&file);
        let known = ledger.entries()[0].origin.known();
        assert_eq!(known, front_end == "mcp", "{front_end:?} {principal:?}");
    }
}

/// Two entries of one writer for one target need another writer's entry
/// for it between them: the person's slot entry written twice with
/// nothing between, or with only an agent's entry for another slot, is
/// refused, naming both; with the agent's entry for the slot between, it
/// loads. Two entries of a later release's front end are nobody's, and
/// load.
#[test]
fn one_writers_two_entries_for_a_target_need_another_writers_between() {
    let base = saved();
    let first = base["entries"][0].clone();
    let other_slot = base["entries"][1].clone();
    let again = by(&first, 9, "tui", None);
    let twice = |between: Option<Value>| {
        let mut file = base.clone();
        let entries = file["entries"].as_array_mut().unwrap();
        entries.extend(between);
        entries.push(again.clone());
        file
    };
    let expect = Refusal::Entry {
        id: 9,
        fault: Fault::Twice(1),
    };
    assert_eq!(refused(&twice(None)), expect);
    let elsewhere = by(&other_slot, 5, "mcp", Some("agent"));
    assert_eq!(refused(&twice(Some(elsewhere))), expect);
    let message = expect.to_string();
    assert!(message.starts_with("entry 9: its writer's entry 1 is for the same target"));
    let agents = by(&first, 5, "mcp", Some("agent"));
    assert_eq!(loads(&twice(Some(agents))).entries().len(), 6);

    let mut file = base.clone();
    let entries = file["entries"].as_array_mut().unwrap();
    entries[0] = by(&first, 1, "later", None);
    entries.push(by(&first, 9, "later", None));
    assert_eq!(loads(&file).entries().len(), 5, "nobody's");
}

/// Elements: the agent's `[1]` twice needs another writer's `[1]` or
/// whole write between, not one to `[2]`.
#[test]
fn an_elements_two_entries_need_another_writers_over_it_between() {
    let base = saved();
    let whole = base["entries"][2].clone();
    let element = |id: u64, index: u32, front_end: &str, principal: Option<&str>| {
        let mut entry = by(&whole, id, front_end, principal);
        entry["index"] = json!(index);
        let one = super::load_tests::state_text(Some(index), &["A"], Some(&["S"]));
        entry["written"] = serde_json::to_value(&one.value).unwrap();
        entry["before"] = serde_json::to_value(&one.before).unwrap();
        entry
    };
    let with = |between: Value| {
        let mut file = base.clone();
        let entries = file["entries"].as_array_mut().unwrap();
        entries.push(element(20, 1, "mcp", Some("agent")));
        entries.push(between);
        entries.push(element(22, 1, "mcp", Some("agent")));
        file
    };
    let other_element = with(element(21, 2, "tui", None));
    let expect = Fault::Twice(20);
    assert_eq!(
        refused(&other_element),
        Refusal::Entry {
            id: 22,
            fault: expect
        }
    );
    assert_eq!(loads(&with(element(21, 1, "tui", None))).entries().len(), 7);
    let persons_whole = by(&whole, 21, "tui", None);
    assert_eq!(loads(&with(persons_whole)).entries().len(), 7);
}
