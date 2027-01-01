//! The Audit Log family's applier and queue on their own (#2921 part 2,
//! PR 5c): what is refused before it is queued, and what the applier
//! keeps through a transaction and puts back when it takes one back.
//! No storage and no writer: a transaction is built and applied.

use super::audit::{AuditLogs, Replaying};
use super::audit_tests::{
    Op, add, configured, encoded, files_after, make, record, recovered, script,
};
use super::delta::{Building, NotQueued, Pending};
use super::family::{Apply, ImageFamily};
use super::replay::{SlotRead, recover};
use crate::audit::{CompletedAuditReceipt, insert_receipt};
use crate::snapshot::journal::{self, LogState, transactions_after};

/// Each entry is held to its own caps as it is queued, as the journal's
/// codec holds it when the writer builds the transaction: a transaction
/// with one that does not pass is not queued, whatever else it holds and
/// however short it is.
#[test]
fn an_entry_the_journal_cannot_keep_is_refused_before_it_is_queued() {
    let over = vec![0x0e; journal::MAX_RECORD_LEN + 1];
    let key = vec![7; crate::audit::MAX_AUDIT_RECEIPT_KEY_BYTES + 1];
    type Unfit<'a> = &'a dyn Fn(&mut Building<'_>);
    let cases: [(&str, Unfit<'_>); 7] = [
        ("a record past its cap", &|building| {
            building.append(5, &over)
        }),
        ("a record numbered 0", &|building| {
            building.append(0, &[0x0e])
        }),
        ("a merged record past its cap", &|building| {
            building.replace(4, &over);
        }),
        ("a merged record numbered 0", &|building| {
            building.replace(0, &[0x0e]);
        }),
        ("settings past their cap", &|building| {
            building.settings(&over)
        }),
        ("a receipt with no key", &|building| {
            building.receipt(1_000, &[])
        }),
        ("a receipt key past its cap", &|building| {
            building.receipt(1_000, &key);
        }),
    ];
    for (what, unfit) in cases {
        // Alone, and after an entry that passes.
        for first in [false, true] {
            let mut pending = Pending::default();
            let mut building = pending.transaction();
            if first {
                building.purge();
            }
            unfit(&mut building);
            assert!(building.octets() <= journal::MAX_TRANSACTION_LEN, "{what}");
            assert_eq!(building.end(), Err(NotQueued::Entry), "{what}");
            assert!(pending.is_empty(), "{what}");
            assert_eq!(pending.octets(), 0, "{what}");
        }
    }
    // At its cap each one is queued, and the writer's codec takes it.
    let most = vec![0x0e; journal::MAX_RECORD_LEN];
    let key = vec![7; crate::audit::MAX_AUDIT_RECEIPT_KEY_BYTES];
    let mut pending = Pending::default();
    let mut building = pending.transaction();
    building.append(5, &most);
    building.replace(4, &most);
    building.settings(&most);
    building.receipt(1_000, &key);
    building.purge();
    building.state(LogState::default());
    let octets = building.end().unwrap();
    let mut transaction = journal::TransactionBuilder::new(1);
    for entry in pending.entries(0..1) {
        transaction.push(&entry).unwrap();
    }
    assert_eq!(transaction.finish().unwrap().len(), octets);
}

/// One transaction of what `fill` queues, numbered `number`.
fn transaction(number: u64, fill: impl FnOnce(&mut Building<'_>)) -> Vec<u8> {
    let mut pending = Pending::default();
    let mut building = pending.transaction();
    fill(&mut building);
    building.end().unwrap();
    let mut transaction = journal::TransactionBuilder::new(number);
    for entry in pending.entries(0..1) {
        transaction.push(&entry).unwrap();
    }
    transaction.finish().unwrap()
}

/// Apply the transaction `octets` hold.
fn apply(replaying: &mut Replaying, octets: &[u8]) -> Result<(), &'static str> {
    let transaction = transactions_after(octets, 0).next().expect("a transaction");
    replaying.apply(transaction.entries())
}

/// The applier knows the octets its state takes as an image after every
/// transaction, without encoding it again: through each kind of change,
/// and through a transaction it takes back.
#[test]
fn the_applier_keeps_the_octets_of_its_image_through_every_change() {
    let mut live = configured();
    let mut replaying = AuditLogs::replaying(live.clone());
    assert_eq!(replaying.image_octets(), None, "not asked yet");
    for (number, op) in (2..).zip(script()) {
        let octets = transaction(number, |building| make(&mut live, &op, building));
        apply(&mut replaying, &octets).unwrap();
        assert_eq!(
            replaying.image_octets(),
            Some(AuditLogs::encode(&live).unwrap().len()),
            "after {op:?}"
        );
    }
    // One that does not fit, after changes of every kind to take back.
    let before = replaying.image_octets();
    let mut tried = live.clone();
    let refused = transaction(1_000, |building| {
        for op in [
            Op::Add(300, 100),
            Op::Merge(0),
            Op::Describe(Some("to take back")),
            Op::Receipt(9),
            Op::Resize(1),
            Op::Purge,
        ] {
            make(&mut tried, &op, building);
        }
        // A receipt the log holds already.
        building.receipt(1_009, &[9]);
    });
    assert_eq!(
        apply(&mut replaying, &refused),
        Err("Receipt entry repeats a receipt the log holds")
    );
    assert_eq!(replaying.image_octets(), before);
    // Everything as it was, Total_Record_Count with it.
    assert_eq!(replaying.into_snapshot(), live);
}

/// Taking a receipt takes others out of the list: those past their
/// retention, wherever they are, and the oldest of a full list. A
/// transaction taken back puts each where it was, and one that applies
/// leaves the list the log's own insert leaves.
#[test]
fn a_receipt_taken_back_puts_the_list_as_it_was() {
    let key = |index: u16| index.to_be_bytes().to_vec();
    type At = fn(u16) -> u64;
    let list = |at: At| -> Vec<CompletedAuditReceipt> {
        (0..256)
            .map(|index| CompletedAuditReceipt::new(key(index), at(index)).unwrap())
            .collect()
    };
    let cases: [(&str, At, usize); 3] = [
        // Every third one is past its retention at 100,000.
        (
            "some past their retention",
            |index| if index % 3 == 0 { 1_000 } else { 90_000 } + u64::from(index),
            171,
        ),
        // None is, and the oldest is in the middle.
        (
            "a full list",
            |index| 90_000 + u64::from(index.abs_diff(100)),
            256,
        ),
        ("all past their retention", |index| u64::from(index), 1),
    ];
    for (what, at, left) in cases {
        let mut live = configured();
        live.completed_receipts = list(at);
        let before = live.clone();
        let taken = transaction(2, |building| building.receipt(100_000, b"new"));
        let again = transaction(2, |building| {
            building.receipt(100_000, b"new");
            building.receipt(100_001, b"new");
        });

        let mut replaying = AuditLogs::replaying(live.clone());
        assert!(apply(&mut replaying, &again).is_err(), "{what}");
        assert_eq!(replaying.into_snapshot(), before, "{what}");

        let mut replaying = AuditLogs::replaying(live.clone());
        apply(&mut replaying, &taken).unwrap();
        let receipt = CompletedAuditReceipt::new(b"new".to_vec(), 100_000).unwrap();
        insert_receipt(&mut live.completed_receipts, receipt).unwrap();
        assert_eq!(live.completed_receipts.len(), left, "{what}");
        assert_eq!(
            replaying.image_octets(),
            Some(AuditLogs::encode(&live).unwrap().len()),
            "{what}"
        );
        assert_eq!(replaying.into_snapshot(), live, "{what}");
    }
}

/// A transaction that leaves a state no slot holds does not fit: no
/// checkpoint could write that state, and the journal would fill behind
/// it. The state stays the last one a slot holds.
#[test]
fn a_transaction_that_leaves_an_image_longer_than_a_slot_does_not_fit() {
    let long = 256 * 1024;
    let most = AuditLogs::MAX_IMAGE_OCTETS;
    let mut live = configured();
    live.capacity = 1_000;
    let mut unqueued = Pending::default();
    let mut building = unqueued.transaction();
    // What one record adds to an image, and how many a slot holds.
    add(&mut live, record(1, long), &mut building);
    let one = AuditLogs::encode(&live).unwrap().len();
    add(&mut live, record(1, long), &mut building);
    let each = AuditLogs::encode(&live).unwrap().len() - one;
    let fit = (most - (one - each)) / each;
    while live.records.len() < fit - 1 {
        add(&mut live, record(1, long), &mut building);
    }
    drop(building);
    let mut replaying = AuditLogs::replaying(live.clone());
    // One more fits a slot.
    let fits = transaction(2, |building| add(&mut live, record(1, long), building));
    apply(&mut replaying, &fits).unwrap();
    let image = AuditLogs::encode(&live).unwrap().len();
    assert_eq!(replaying.image_octets(), Some(image));
    assert!(most - image < each);
    // The one after it does not.
    let mut over = live.clone();
    let too_many = transaction(3, |building| add(&mut over, record(1, long), building));
    assert!(AuditLogs::encode(&over).is_err());
    assert_eq!(
        apply(&mut replaying, &too_many),
        Err("transaction leaves an image longer than a slot holds")
    );
    assert_eq!(replaying.image_octets(), Some(image));
    // Nor one that only makes a held record longer, by one octet more
    // than a slot has left; by one octet less it fits.
    let number = live.total_record_count;
    let left = most - image;
    let longer = encoded(&record(1, long + left + 1));
    let merged = transaction(3, |building| building.replace(number, &longer));
    assert_eq!(
        apply(&mut replaying, &merged),
        Err("transaction leaves an image longer than a slot holds")
    );
    let filling = record(1, long + left);
    let merged = transaction(3, |building| building.replace(number, &encoded(&filling)));
    apply(&mut replaying, &merged).unwrap();
    assert_eq!(replaying.image_octets(), Some(most));
    live.records.last_mut().unwrap().record = filling;
    assert_eq!(AuditLogs::encode(&live).unwrap().len(), most);
    assert_eq!(replaying.into_snapshot(), live);
}

/// A start that reads an image from a slot of this family's version
/// takes the slot's length as the image's measure and encodes nothing:
/// the length it is told is the one a transaction moves on. A slot of an
/// older version is measured by encoding, as its state is held in another
/// layout; and a start reports the measure it took.
#[test]
fn a_version_5_slot_s_length_is_the_measure_and_nothing_is_encoded() {
    let mut live = configured();
    let mut replaying = AuditLogs::replaying(live.clone());
    // Not the encoded length: only a measure taken from the slot gives it.
    let told = 10_000;
    replaying.slot_octets(told);
    let first = transaction(2, |building| make(&mut live, &Op::Add(1, 40), building));
    apply(&mut replaying, &first).unwrap();
    let image = AuditLogs::encode(&live).unwrap().len();
    let grew = image - AuditLogs::encode(&configured()).unwrap().len();
    assert_eq!(replaying.image_octets(), Some(told + grew));
    // A measure taken is not taken again from a slot.
    replaying.slot_octets(1);
    assert_eq!(replaying.image_octets(), Some(told + grew));

    // Through a start's read of files a log wrote: the newest slot's
    // length, moved on by the journal's transactions; and the slot's
    // length alone beside a journal that holds none.
    let (files, state) = files_after(&script());
    let found = recovered(&files);
    assert_eq!(
        found.image_octets,
        Some(AuditLogs::encode(&state).unwrap().len())
    );
    let slot = files.slot(found.slot.unwrap()).unwrap();
    let most = AuditLogs::MAX_IMAGE_OCTETS;
    let blank = journal::new_journal(state.object_identifier);
    let read = |slot: &[u8]| {
        recover::<AuditLogs>(
            state.object_identifier,
            [SlotRead::of(Some(slot), most), SlotRead::of(None, most)],
            Some(&blank),
        )
        .unwrap()
        .image_octets
    };
    assert_eq!(read(&slot), Some(slot.len()));
    // 0.16's slot is measured when the log starts, by encoding.
    let old = crate::audit::persistence::codec::encode(&state).unwrap();
    assert_eq!(read(&old), None);
}
