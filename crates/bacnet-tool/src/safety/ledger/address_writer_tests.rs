//! One writer, one device, two addresses (#2988): a second route to the
//! device, or the device re-addressed. Each address keeps its own entries,
//! and a write never goes on with an entry that an entry at the other
//! address came after, so reverting newest first unwinds the writes in
//! the order they were made.

use super::tests::state_text;
use super::writer_tests::{agent, at, empty, twice};
use super::*;

/// The device's second address.
fn second() -> DeviceAddress {
    DeviceAddress::local(&[10, 0, 0, 101, 0xBA, 0xC0]).unwrap()
}

/// `item` at the second address.
fn there(mut item: Planned) -> Planned {
    item.spec.address = second();
    item
}

/// `item` recorded by the agent and applied; its entry.
fn wrote(ledger: &mut Ledger, item: &Planned) -> Option<Entry> {
    let id = ledger.begin(item, "r", "t", Place::default(), &agent());
    if id == COVERED {
        ledger.covered(item, Place::default(), &agent());
        return None;
    }
    ledger.finish(id, Some(true), &[]);
    ledger.entries().iter().find(|e| e.id == id).cloned()
}

/// The ids newest first.
fn order(ledger: &Ledger) -> Vec<u64> {
    ledger.newest_first().iter().map(|e| e.id).collect()
}

/// The review's case: slot 8 at the first address, then at the second,
/// then at the first again. The third write is an entry of its own over
/// the second's value, not a change to the first entry (whose place in the
/// revert order would then be above the second's, leaving the second's to
/// find a value it never wrote): newest first, each entry's revert finds
/// what it wrote and puts back what was under it, ending with the empty
/// slot.
#[test]
fn a_write_after_one_at_another_address_is_an_entry_of_its_own() {
    let mut ledger = empty();
    let first = wrote(&mut ledger, &at(8, Some(1.0), None)).unwrap();
    let middle = wrote(&mut ledger, &there(at(8, Some(2.0), Some(1.0)))).unwrap();
    let last = wrote(&mut ledger, &at(8, Some(3.0), Some(2.0))).unwrap();
    assert!(last.id != first.id && last.id != middle.id, "a fresh entry");
    assert_eq!(order(&ledger), [last.id, middle.id, first.id]);
    let undo = |entry: &Entry| entry.undo().map(|u| u.bytes);
    assert_eq!(undo(&last), Some(super::tests::stored(2.0).bytes));
    assert_eq!(undo(&middle), Some(super::tests::stored(1.0).bytes));
    assert_eq!(undo(&first), Some(NULL.to_vec()));
    assert_eq!(ledger.newer(&first).map(|e| e.id), Some(last.id));
    assert_eq!(ledger.later(&first), None, "one writer");
    assert_eq!(twice(ledger.entries()), None);

    // At one address alone, the writer's writes go on with one entry.
    let mut ledger = empty();
    let one = wrote(&mut ledger, &at(8, Some(1.0), None)).unwrap();
    let again = wrote(&mut ledger, &at(8, Some(3.0), Some(1.0))).unwrap();
    assert_eq!(again.id, one.id);
    assert_eq!(undo(&again), Some(NULL.to_vec()), "the first old value");
}

/// The array's case: the whole State_Text at the first address, `[2]` at
/// the second, then `[2]` again at the first. The whole entry would cover
/// that last write, folding it into what the whole entry wrote and leaving
/// the second address's `[2]` entry to find a value it never wrote; it is
/// an entry of its own instead, reverted first.
#[test]
fn an_element_write_after_one_at_another_address_is_not_covered() {
    let mut ledger = empty();
    let whole = state_text(None, &["W1", "W2", "W3"], Some(&["S1", "S2", "S3"]));
    let whole = wrote(&mut ledger, &whole).unwrap();
    let middle = there(state_text(Some(2), &["A"], Some(&["W2"])));
    let middle = wrote(&mut ledger, &middle).unwrap();
    let last = state_text(Some(2), &["B"], Some(&["A"]));
    let last = wrote(&mut ledger, &last).expect("not covered");
    assert_eq!(order(&ledger), [last.id, middle.id, whole.id]);
    let written = |entry: &Entry| entry.written.bytes.clone();
    let texts = |values: &[&str]| super::tests::texts(values).bytes;
    assert_eq!(written(&whole), texts(&["W1", "W2", "W3"]), "as written");
    assert_eq!(last.undo().map(|u| u.bytes), Some(texts(&["A"])));
    assert_eq!(twice(ledger.entries()), None);

    // At one address alone, the whole entry covers it.
    let mut ledger = empty();
    let whole = state_text(None, &["W1", "W2", "W3"], Some(&["S1", "S2", "S3"]));
    wrote(&mut ledger, &whole).unwrap();
    let element = state_text(Some(2), &["B"], Some(&["W2"]));
    assert_eq!(wrote(&mut ledger, &element), None, "covered");
    let [only] = ledger.entries() else {
        panic!("{:?}", ledger.entries());
    };
    assert_eq!(only.written.bytes, texts(&["W1", "B", "W3"]));
}
