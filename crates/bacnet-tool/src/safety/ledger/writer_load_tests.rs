//! What a ledger file may say of its writers (#2988): who an entry's
//! writer is, and that entries of one writer for one target with nothing
//! between them still load.

use serde_json::{Value, json};

use super::load_tests::{fault, saved};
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
/// MCP or the one-shot CLI (#2979) without one or with an empty one, and a
/// principal or front end name that is empty, over 256 bytes or holds a
/// control character. A later release's front end loads, its entries
/// nobody's.
#[test]
fn a_writer_no_release_writes_as_is_refused() {
    let long = "a".repeat(257);
    for (front_end, principal) in [
        ("tui", Some("someone")),
        ("mcp", None),
        ("mcp", Some("")),
        ("cli", None),
        ("cli", Some("")),
        ("cli", Some("ops\u{1b}[2J")),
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
            why.to_string()
                .starts_with("its writer breaks the rule that "),
            "{why}"
        );
    }
    let most = "a".repeat(256);
    for (front_end, principal) in [
        ("mcp", Some(most.as_str())),
        ("mcp", Some("ops ünïcode")),
        ("cli", Some("ops")),
        ("later", Some("agent")),
        ("later", None),
    ] {
        let mut file = saved();
        file["entries"][0] = by(&file["entries"][0], 1, front_end, principal);
        let ledger = loads(&file);
        let known = ledger.entries()[0].origin.known();
        let ours = ["mcp", "cli"].contains(&front_end);
        assert_eq!(known, ours, "{front_end:?} {principal:?}");
    }
}

/// Two entries of one writer for one target with nothing between them,
/// which `begin` never leaves but a person deleting a stuck entry from the
/// file can (#2988), load, save and revert newest first: the person's
/// slot entry twice, with nothing between or only an agent's entry for
/// another slot, and the agent's `[1]` twice with only the person's `[2]`
/// between. The older waits for the newer ([`Ledger::newer`]), so nothing
/// locks the ledger.
#[test]
fn one_writers_adjacent_entries_load_save_and_revert_newest_first() {
    let base = saved();
    let first = base["entries"][0].clone();
    let other_slot = base["entries"][1].clone();
    let whole = base["entries"][2].clone();
    let element = |id: u64, index: u32, front_end: &str, principal: Option<&str>| {
        let mut entry = by(&whole, id, front_end, principal);
        entry["index"] = json!(index);
        let one = super::load_tests::state_text(Some(index), &["A"], Some(&["S"]));
        entry["written"] = serde_json::to_value(&one.value).unwrap();
        entry["before"] = serde_json::to_value(&one.before).unwrap();
        entry
    };
    let slot_twice = |between: Option<Value>| {
        let mut file = base.clone();
        let entries = file["entries"].as_array_mut().unwrap();
        entries.extend(between);
        entries.push(by(&first, 9, "tui", None));
        (file, 1, 9)
    };
    let mut element_twice = base.clone();
    let entries = element_twice["entries"].as_array_mut().unwrap();
    entries.push(element(20, 1, "mcp", Some("agent")));
    entries.push(element(21, 2, "tui", None));
    entries.push(element(22, 1, "mcp", Some("agent")));
    let elsewhere = by(&other_slot, 5, "mcp", Some("agent"));
    for (file, older, newer) in [
        slot_twice(None),
        slot_twice(Some(elsewhere)),
        (element_twice, 20, 22),
    ] {
        let pair = Some((older, newer));
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(super::load_tests::file(dir.path()), file.to_string()).unwrap();
        let mut ledger = Ledger::open(dir.path()).expect("loads");
        let entries = ledger.entries();
        assert_eq!(super::writer_tests::twice(entries), pair);
        let entry = |id: u64| entries.iter().find(|e| e.id == id).unwrap().clone();
        let (older, newer) = (entry(older), entry(newer));
        assert_eq!(ledger.newer(&older).map(|e| e.id), Some(newer.id));
        assert_eq!(ledger.later(&older).map(|e| e.id), None);
        assert_eq!(ledger.newest_first()[0].id, newer.id);
        ledger.save().expect("saves");
        ledger.remove(newer.id);
        assert_eq!(ledger.newer(&older).map(|e| e.id), None);
        ledger.save().expect("saves");
        assert_eq!(
            Ledger::open(dir.path()).unwrap().entries(),
            ledger.entries()
        );
    }

    let mut file = base.clone();
    let entries = file["entries"].as_array_mut().unwrap();
    entries[0] = by(&first, 1, "later", None);
    entries.push(by(&first, 9, "later", None));
    assert_eq!(loads(&file).entries().len(), 5, "nobody's");
}
