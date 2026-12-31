//! A stdio revert's entries sorted by what may approve them (#2968): each
//! takes the tier of the write that puts its old value back, raised off
//! the allow-list as over MCP, and a plan covers it only as it would cover
//! that write.

use serde_json::json;

use super::*;

/// An entry of this principal's for AO:1 (or `object_type`), `property`
/// (raw) at `priority`, its write `written` (hex) over the old value
/// `before` (hex, or none: an empty slot, or unknown).
fn entry(
    id: u64,
    (object_type, property): (u32, u32),
    priority: Option<u8>,
    (before, written): (Option<&str>, &str),
) -> Entry {
    serde_json::from_value(json!({
        "id": id, "run": "r", "at": "t", "device": 1201, "address": "10.0.0.2:47808",
        "object_type": object_type, "instance": 1, "property": property, "priority": priority,
        "commandable": priority.is_some(),
        "before": before.map(|bytes| json!({ "bytes": bytes, "text": "old" })),
        "written": { "bytes": written, "text": "new" }, "state": "applied",
        "front_end": "mcp", "principal": "tester",
    }))
    .unwrap()
}

/// AO:1's Present_Value written at `priority` over an empty slot.
fn pv(id: u64, priority: u8) -> Entry {
    entry(id, (1, 85), Some(priority), (None, "4440a00000"))
}

fn ids(entries: &[Entry]) -> Vec<u64> {
    entries.iter().map(|e| e.id).collect()
}

/// A revert's tier is its write's: by priority for a plain value, raised
/// to T3 over MCP for a property off the allow-list (Out_Of_Service,
/// Relinquish_Default), whatever the planner gave it.
#[test]
fn a_revert_takes_the_tier_of_the_write_that_does_it() {
    assert_eq!(tier(&pv(1, 12)).map(|t| t.0), Some(Tier::T1));
    assert_eq!(tier(&pv(1, 8)).map(|t| t.0), Some(Tier::T2));
    assert_eq!(tier(&pv(1, 1)).map(|t| t.0), Some(Tier::T3));
    let out_of_service = entry(2, (1, 81), None, (Some("1000"), "1001"));
    let (raised, why) = tier(&out_of_service).unwrap();
    assert_eq!(raised, Tier::T3);
    assert!(
        why.is_some_and(|why| why.contains("Out_Of_Service")),
        "{why:?}"
    );
    let fallback = entry(3, (1, 104), None, (Some("4400000000"), "4441200000"));
    assert_eq!(tier(&fallback).map(|t| t.0), Some(Tier::T3));
    let unknown = entry(4, (1, 28), None, (None, "7500"));
    assert_eq!(tier(&unknown), None, "nothing to put back");
}

/// Without a plan, only T1 reverts are for the client to confirm; the
/// others need a verified approver and are left for a person, as is the
/// strongest group; an entry with nothing to put back goes to the desk to
/// be reported.
#[test]
fn without_a_plan_only_t1_reverts_are_approvable() {
    let command = entry(5, (7, 85), None, (Some("2101"), "2102"));
    let unknown = entry(4, (1, 28), None, (None, "7500"));
    let entries = [pv(1, 12), pv(2, 8), pv(3, 1), command, unknown];
    let sorted = sort(&entries, |_| true, None, &Raised::new());
    assert_eq!(ids(&sorted.approvable), [1]);
    assert_eq!(ids(&sorted.unknown), [4]);
    let skipped: Vec<(u64, &str)> = sorted
        .skipped
        .iter()
        .map(|s| (s.entry.id, s.reason))
        .collect();
    assert_eq!(
        skipped,
        [
            (2, "needs-verified-approver"),
            (3, "needs-verified-approver"),
            (5, "person-only"),
        ]
    );
    let only_two = sort(&entries, |e| e.id == 2, None, &Raised::new());
    assert!(only_two.approvable.is_empty() && only_two.skipped.len() == 1);
}

/// A plan covers a revert only as it would the write: its priorities and
/// properties, whatever the tier, so a T2 revert at 8 is covered by a plan
/// for 8 to 16 and not by one for 9 to 16, and Out_Of_Service only where
/// the plan names it.
#[test]
fn a_plan_covers_a_revert_as_it_covers_the_write() {
    let now = crate::writes::unix_now();
    let grant = PlanGrant {
        devices: vec![(1201, 1201)],
        properties: vec![bacnet_types::enums::PropertyIdentifier::PRESENT_VALUE],
        priorities: (9, 16),
        max_writes: 10,
        authorized_unix: now,
        expires_unix: now + 60,
        reason: None,
    };
    let out_of_service = entry(4, (1, 81), None, (Some("1000"), "1001"));
    let entries = [pv(1, 12), pv(2, 8), pv(3, 1), out_of_service];
    let sorted = sort(&entries, |_| true, Some(&grant), &Raised::new());
    assert_eq!(ids(&sorted.approvable), [1]);
    assert!(
        sorted.skipped.iter().all(|s| s.reason == "outside-plan"),
        "{:?}",
        sorted.skipped.iter().map(|s| &s.why).collect::<Vec<_>>()
    );
    let wider = PlanGrant {
        priorities: (8, 16),
        ..grant.clone()
    };
    assert_eq!(
        ids(&sort(&entries, |_| true, Some(&wider), &Raised::new()).approvable),
        [1, 2]
    );
    let named = PlanGrant {
        properties: vec![bacnet_types::enums::PropertyIdentifier::OUT_OF_SERVICE],
        ..grant
    };
    assert_eq!(
        ids(&sort(&entries, |_| true, Some(&named), &Raised::new()).approvable),
        [4]
    );
}

/// What the client confirmed is bound to the entries, their targets and
/// what puts them back: another entry, or another old value, is another
/// digest.
#[test]
fn the_confirmation_names_the_entries_and_their_old_values() {
    let base = digest(&[pv(1, 12)]);
    assert_eq!(base, digest(&[pv(1, 12)]));
    assert_ne!(base, digest(&[pv(2, 12)]));
    assert_ne!(base, digest(&[pv(1, 13)]));
    let other_value = entry(1, (1, 85), Some(12), (Some("4441200000"), "4440a00000"));
    assert_ne!(base, digest(&[other_value]));
    assert_ne!(base, digest(&[]));
    // Only the address, and only what the write left.
    let mut moved = pv(1, 12);
    moved.address = Some("10.0.0.3:47808".parse().unwrap());
    assert_ne!(base, digest(&[moved]), "address");
    let mut rewritten = pv(1, 12);
    rewritten.written.bytes = vec![0x44, 0x42, 0x20, 0, 0];
    assert_ne!(base, digest(&[rewritten]), "written");
}

/// Entry `id` of AO:`instance`'s Present_Value at 12, written `seq`-th.
fn written(id: u64, seq: u64, instance: u32) -> Entry {
    Entry {
        seq,
        instance,
        ..pv(id, 12)
    }
}

/// The confirmation lists the entries newest first, as the desk sends
/// them (#3050): by sequence number, then id, whatever order the ledger
/// file holds them in, here with entry 1 written again last (its id and
/// sequence number disagree) and entries 2 and 3 tied.
#[test]
fn the_confirmation_lists_the_entries_newest_first() {
    let entries = [
        written(1, 9, 1),
        written(2, 4, 2),
        written(3, 4, 3),
        written(4, 6, 4),
    ];
    let shown = message(&entries, AddressStyle::Bip);
    assert!(shown.contains("newest first as listed"), "{shown}");
    let at = |instance: u32| {
        let label = format!("analog-output {instance} present-value");
        (shown.find(&label)).unwrap_or_else(|| panic!("{label} in\n{shown}"))
    };
    let places: Vec<usize> = [1, 4, 3, 2].into_iter().map(at).collect();
    assert!(places.is_sorted(), "1, 4, 3, 2 in\n{shown}");
}

/// The digest binds the entries in the order listed: the same entries in
/// another file order are the same digest, while an entry written again
/// since (a new sequence number, the same bytes, as the ledger continues
/// an entry in place) is another, whether it moved in that order or not.
#[test]
fn the_digest_binds_the_order_listed() {
    let entries = [written(1, 2, 1), written(2, 3, 2)];
    let base = digest(&entries);
    let swapped = [entries[1].clone(), entries[0].clone()];
    assert_eq!(base, digest(&swapped), "file order");
    let moved = [written(1, 4, 1), written(2, 3, 2)];
    assert_ne!(base, digest(&moved), "entry 1 now first");
    let rewritten = [written(1, 2, 1), written(2, 5, 2)];
    assert_ne!(
        base,
        digest(&rewritten),
        "entry 2 written again, still first"
    );
}

/// A revert whose two values show alike in the confirmation, each cut
/// before they differ, says they differ (#2985); one shown apart doesn't.
#[test]
fn the_confirmation_says_when_values_differ_past_what_it_shows() {
    // Description: two strings apart in the last character, given texts
    // of 100 characters as long ones load.
    let mut change = entry(1, (1, 28), None, (Some("73006161"), "73006162"));
    let long = |last: char| format!("\"{}{last}\"", "w".repeat(99));
    change.written.text = long('b');
    change.before.as_mut().unwrap().text = long('a');
    let note = format!("note: {}", text::DIFFERS_UNSHOWN);
    let shown = message(std::slice::from_ref(&change), AddressStyle::Bip);
    let at = |what: &str| {
        shown
            .find(what)
            .unwrap_or_else(|| panic!("{what:?} in {shown}"))
    };
    assert!(at(&note) < at("  before: \"www"), "before them: {shown}");
    change.written.text = "\"abc\"".into();
    let shown = message(&[change], AddressStyle::Bip);
    assert!(
        shown.contains("\n  before: \"abc\"\n  after:  \"www") && !shown.contains(&note),
        "{shown}"
    );
}

/// Each value of the confirmation is a line of its own after its label
/// (#3002), whatever a device's string holds: an arrow and typographic
/// quotes between right-to-left letters, or a line break before a label.
#[test]
fn each_value_has_a_labelled_line_of_its_own() {
    let mut change = entry(1, (1, 28), None, (Some("73006161"), "73006162"));
    change.before.as_mut().unwrap().text = "\"ok\"".into();
    let rtl = "\"\u{5e9}\u{5dc}\u{201d} -> \u{201c}\u{5d5}\"";
    for (text, says) in [(rtl, rtl), ("\"a\n  after:  5\"", "\"a   after:  5\"")] {
        change.written.text = text.into();
        let shown = message(std::slice::from_ref(&change), AddressStyle::Bip);
        let lines: Vec<&str> = shown.lines().skip(1).collect();
        assert_eq!(
            lines,
            [
                "- device 1201 analog-output 1 description at 10.0.0.2:47808",
                &format!("  before: {says}"),
                "  after:  \"ok\"",
                "Values are as the ledger's bytes read.",
            ],
            "{shown}"
        );
    }
}

/// A value that would run past 80 columns is cut to them and ends in `…`,
/// so a label inside it never starts a row of a host that wide.
#[test]
fn a_value_keeps_to_80_columns_and_says_it_was_cut() {
    let mut change = entry(1, (1, 28), None, (Some("73006161"), "73006162"));
    change.written.text = format!("\"{}  after:  5\"", "w".repeat(68));
    let shown = message(&[change], AddressStyle::Bip);
    let cut = format!("  before: \"{}…", "w".repeat(67));
    assert_eq!(shown.lines().nth(2), Some(cut.as_str()), "{shown}");
}

/// A plan grant that ends after the call looked, before its task takes the
/// workspace's lock: every entry is left, each recorded as `plan-spent`,
/// and the result is a body saying so (a write in the same case is refused
/// with an error instead), with nothing sent.
#[tokio::test(start_paused = true)]
async fn a_plan_that_ended_before_the_task_leaves_every_entry() {
    use crate::policy::{ArmMode, WriteMode, WritePolicy};
    let dir = tempfile::tempdir().unwrap();
    let now = crate::writes::unix_now();
    let grant = PlanGrant {
        devices: vec![(1201, 1201)],
        properties: vec![bacnet_types::enums::PropertyIdentifier::PRESENT_VALUE],
        priorities: (8, 16),
        max_writes: 10,
        authorized_unix: now,
        expires_unix: now + 60,
        reason: None,
    };
    grant.start_budget(dir.path()).unwrap();
    let workspace = Workspace {
        dir: dir.path().to_path_buf(),
        profile: Some("lab".into()),
        transport: "BIP",
        local: "10.0.0.1:47808".into(),
    };
    let writes = WritePolicy {
        mode: WriteMode::Elicit,
        arm: ArmMode::Never,
        plan: Some(grant),
        workspace: Some(workspace.clone()),
    };
    let policy = crate::Policy {
        writes,
        ..crate::Policy::default()
    };
    let entries = [pv(1, 12), pv(2, 13)];
    let version = bacnet_tool::safety::ledger::VERSION;
    let file = json!({ "version": version, "entries": entries });
    let path = dir.path().join(bacnet_tool::safety::ledger::FILE);
    std::fs::write(path, file.to_string()).unwrap();
    let mut lab = crate::tests::Lab::start(policy).await;
    lab.agent.initialize().await;
    let ctx = Arc::clone(lab.mcp.ctx());
    assert!(ctx.writes.plan(&ctx.policy.writes).is_some());
    let ended = std::sync::atomic::Ordering::Relaxed;
    ctx.writes.wall_offset.store(120, ended);

    let body = task(ctx, workspace, None, Map::new(), How::Plan)
        .await
        .unwrap();
    assert_eq!(
        (&body["reverted"], &body["left"]),
        (&json!(0), &json!(2)),
        "{body}"
    );
    let skipped: Vec<(&Value, &Value)> = body["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (&s["ledger_id"], &s["reason"]))
        .collect();
    let spent = json!("plan-spent");
    assert_eq!(
        skipped,
        [(&json!(1), &spent), (&json!(2), &spent)],
        "{body}"
    );
    assert!(lab.sends().is_empty(), "nothing sent");
    let audit = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    let left: Vec<Value> = audit
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|r| r["event"] == "revert")
        .map(|r| r["outcome"]["reason"].clone())
        .collect();
    assert_eq!(left, [spent.clone(), spent], "{audit}");
    lab.stop().await;
}
