//! A revert's preview lists its writes as the desk sends them, newest
//! first, and says what goes out ([`undo_preview`], [`Preview::requests`],
//! #3050).

use serde_json::json;

use super::*;

/// The agent's entry `id`, written `seq`-th, to AV:`instance`'s
/// Present_Value at priority 8 over an empty slot: its revert relinquishes.
fn entry(id: u64, seq: u64, instance: u32) -> Entry {
    serde_json::from_value(json!({
        "id": id, "run": "r", "at": "t", "device": 100, "address": "10.0.0.100:47808",
        "object_type": 2, "instance": instance, "property": 85, "priority": 8,
        "commandable": true, "before": null,
        "written": { "bytes": "4440a00000", "text": "5" }, "state": "applied", "seq": seq,
        "front_end": "mcp", "principal": "tester",
    }))
    .unwrap()
}

/// The instances `preview` writes, in its order.
fn instances(preview: &Preview) -> Vec<u32> {
    (preview.items.iter())
        .map(|item| item.spec.object.instance_number())
        .collect()
}

/// Four entries as a ledger file holds them, oldest first, two of them
/// tied on their sequence number: the preview lists them by sequence
/// number, then id, both highest first, whatever order they come in, as
/// the ledger hands them to the desk to send ([`Entry::revert_order`]).
#[test]
fn a_reverts_preview_lists_its_writes_newest_first() {
    let file = vec![
        entry(1, 1, 1),
        entry(2, 3, 2),
        entry(3, 2, 3),
        entry(4, 3, 4),
    ];
    let address = file[0].address.clone().unwrap();
    let preview = undo_preview(&file, &address, None).unwrap();
    assert!(preview.reverts && !preview.batch, "{preview:?}");
    assert_eq!(instances(&preview), [4, 2, 3, 1]);
    let reversed: Vec<Entry> = file.iter().rev().cloned().collect();
    let again = undo_preview(&reversed, &address, None).unwrap();
    assert_eq!(instances(&again), [4, 2, 3, 1], "whatever the order given");
    assert_eq!(
        preview.requests("10.0.0.100:47808"),
        "4 WriteProperty requests to device 100 at 10.0.0.100:47808, one after another, \
         newest first"
    );
}

/// One write goes as one WriteProperty, a revert's of one included, and a
/// batch as one WritePropertyMultiple of them all: only a revert's
/// preview ([`Preview::reverts`]) says a WriteProperty goes for each.
#[test]
fn a_preview_says_what_goes_out() {
    let single = undo_preview(
        &[entry(1, 1, 1)],
        &"10.0.0.100:47808".parse().unwrap(),
        None,
    );
    let single = single.unwrap();
    assert_eq!(single.requests("A"), "one WriteProperty to device 100 at A");
    let batch = Preview {
        batch: true,
        reverts: false,
        items: vec![single.items[0].clone(), single.items[0].clone()],
        ..single
    };
    assert_eq!(
        batch.requests("A"),
        "one WritePropertyMultiple of 2 write(s) to device 100 at A"
    );
}
