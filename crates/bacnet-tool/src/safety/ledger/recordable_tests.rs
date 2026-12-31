//! The check asked when a write is planned (#3332) gives the answer the
//! save gives once the write is recorded, whatever the ledger holds, and
//! changes nothing.

use super::load_tests::state_text;
use super::*;

/// State_Text of multi-state value `instance`, whole or one element.
fn on(instance: u32, index: Option<u32>) -> Planned {
    let mut item = state_text(index, &["A"], Some(&["S"]));
    let kind = ObjectType::MULTI_STATE_VALUE;
    item.spec.object = ObjectIdentifier::new(kind, instance).unwrap();
    item
}

/// Record `item` by `writer` in `ledger` as applied: its entry's id.
fn applied(ledger: &mut Ledger, item: &Planned, writer: &Origin) -> u64 {
    let id = ledger.begin(item, "r", "t", Place::default(), writer);
    ledger.finish(id, Some(true), &[]);
    id
}

/// Leave the newest entry one that the person's next write of the whole
/// array `array` drops: the person writes it whole, then each of `others`,
/// an agent one element and the person another, and the agent's change is
/// reverted.
fn newest_goes_with_the_array(ledger: &mut Ledger, array: u32, others: &[u32]) {
    let (person, agent) = (Origin::tui(), Origin::mcp("agent"));
    applied(ledger, &on(array, None), &person);
    for &other in others {
        applied(ledger, &on(other, None), &person);
    }
    let theirs = applied(ledger, &on(array, Some(1)), &agent);
    applied(ledger, &on(array, Some(2)), &person);
    ledger.remove(theirs);
}

/// What the check says of `items`, and then what the save says with them
/// recorded: the ledger is left with them recorded, and their ids given.
fn early_and_late(
    ledger: &mut Ledger,
    items: &[Planned],
    writer: &Origin,
) -> (Result<(), String>, Result<(), String>, Vec<u64>) {
    let before = ledger.entries.clone();
    let early = ledger.recordable(items, Place::default(), writer);
    assert_eq!(ledger.entries, before, "asking changes nothing");
    let ids = ledger.begin_all(items, Place::default(), writer);
    let late = ledger.text(check::RECORD_LIMIT).map(drop);
    (early, late, ids)
}

/// A batch whose whole-array write drops the entry with the last id, then
/// adds an entry: the new one's id is one no entry left has, so the batch
/// is taken, as the save takes it.
#[test]
fn a_batch_that_drops_the_newest_entry_is_taken() {
    let mut ledger = Ledger {
        path: PathBuf::new(),
        entries: Vec::new(),
    };
    newest_goes_with_the_array(&mut ledger, 1, &[2, 3]);
    let held: Vec<u64> = ledger.entries.iter().map(|e| e.id).collect();
    assert_eq!(held, [1, 2, 3, 5]);
    let batch = [on(1, None), on(9, None)];
    let (early, late, _) = early_and_late(&mut ledger, &batch, &Origin::tui());
    assert_eq!((early, late), (Ok(()), Ok(())));
}

/// Over a fixed run of random batches by two writers to a few targets, at
/// two addresses, whole and by element, some with a write no ledger
/// records and some that drop the newest entry, the check says what the
/// save does.
#[test]
fn the_check_agrees_with_the_save_over_random_batches() {
    // xorshift64: the same writes on every run.
    let mut state = 0x3332_u64;
    let mut next = move |below: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % below
    };
    let writers = [Origin::tui(), Origin::mcp("agent")];
    let mut ledger = Ledger {
        path: PathBuf::new(),
        entries: Vec::new(),
    };
    let (mut taken, mut refused, mut dropped) = (0, 0, 0);
    for _ in 0..1_000 {
        let mut items: Vec<Planned> = (0..=next(3))
            .map(|_| {
                let index = [None, Some(1), Some(2)][next(3) as usize];
                let mut item = on(next(3) as u32, index);
                item.spec.device = 100 + next(2) as u32;
                let mac = [10, 0, 0, next(2) as u8, 0xBA, 0xC0];
                item.spec.address = DeviceAddress::local(&mac).unwrap();
                item
            })
            .collect();
        let mut writer = &writers[next(2) as usize];
        if next(8) == 0 {
            let array = 10 + next(3) as u32;
            newest_goes_with_the_array(&mut ledger, array, &[20, 21]);
            items = vec![on(array, None), on(30 + next(8) as u32, None)];
            writer = &writers[0];
        }
        if next(8) == 0 {
            let at = next(items.len() as u64) as usize;
            items[at].spec.property = PropertyIdentifier::ALL;
        }
        let backup = ledger.entries.clone();
        let newest = backup.iter().map(|e| e.id).max();
        let (early, late, ids) = early_and_late(&mut ledger, &items, writer);
        assert_eq!(early, late);
        if late.is_err() {
            refused += 1;
            ledger.entries = backup;
            continue;
        }
        taken += 1;
        dropped += usize::from(!ledger.entries.iter().any(|e| Some(e.id) == newest));
        for id in ids {
            ledger.finish(id, Some(true), &[]);
        }
        for _ in 0..next(3) {
            if !ledger.entries.is_empty() {
                let at = next(ledger.entries.len() as u64) as usize;
                ledger.entries.remove(at);
            }
        }
    }
    assert!(
        taken > 100 && refused > 50 && dropped > 50,
        "{taken} {refused} {dropped}"
    );
}

/// Asking changes nothing, and one write the ledger can't record refuses
/// the whole batch, naming it.
#[test]
fn one_write_it_cannot_record_refuses_the_batch() {
    let ledger = Ledger {
        path: PathBuf::new(),
        entries: Vec::new(),
    };
    let good = state_text(Some(1), &["A"], Some(&["S"]));
    let mut bad = state_text(None, &["A"], Some(&["S"]));
    bad.spec.property = PropertyIdentifier::ALL;
    let (place, writer) = (Place::default(), Origin::tui());
    assert_eq!(
        ledger.recordable(std::slice::from_ref(&good), place, &writer),
        Ok(())
    );
    let why = ledger.recordable(&[good, bad], place, &writer).unwrap_err();
    assert!(why.contains(" all can't be recorded: "), "{why}");
    assert!(ledger.entries.is_empty());
}
