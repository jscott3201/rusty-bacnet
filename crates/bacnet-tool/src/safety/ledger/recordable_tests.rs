//! The check asked when a write is planned (#3332) judges the ledger the
//! write would leave: the entries it looks at are the ones recording the
//! write leaves, whatever the ledger holds, and it changes nothing.

use super::load_tests::state_text;
use super::*;

/// Over a fixed run of random writes by two writers to a few targets, at
/// two addresses, whole and by element, the entries checked are the ones
/// [`Ledger::begin_all`] leaves in the ledger itself.
#[test]
fn what_is_checked_is_what_recording_leaves() {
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
    let (mut merged, mut fresh) = (0, 0);
    for _ in 0..1_000 {
        let items: Vec<Planned> = (0..=next(3))
            .map(|_| {
                let index = [None, Some(1), Some(2)][next(3) as usize];
                let mut item = state_text(index, &["A"], Some(&["S"]));
                item.spec.device = 100 + next(2) as u32;
                let kind = ObjectType::MULTI_STATE_VALUE;
                item.spec.object = ObjectIdentifier::new(kind, next(3) as u32).unwrap();
                let mac = [10, 0, 0, next(2) as u8, 0xBA, 0xC0];
                item.spec.address = DeviceAddress::local(&mac).unwrap();
                item
            })
            .collect();
        let writer = &writers[next(2) as usize];
        let (kept, trial) = ledger.trial(&items, Place::default(), writer);
        let mut checked: Vec<Entry> = kept.into_iter().chain(&trial.entries).cloned().collect();
        let before = ledger.entries.len();
        let ids = ledger.begin_all(&items, Place::default(), writer);
        // The two were recorded a moment apart.
        let mut left = ledger.entries.clone();
        for entry in checked.iter_mut().chain(&mut left) {
            entry.at.clear();
        }
        checked.sort_by_key(|e| e.id);
        left.sort_by_key(|e| e.id);
        assert_eq!(checked, left);
        if ledger.entries.len() > before {
            fresh += 1;
        } else {
            merged += 1;
        }
        for id in ids {
            ledger.finish(id, Some(true), &[]);
        }
        if next(4) == 0 && !ledger.entries.is_empty() {
            let at = next(ledger.entries.len() as u64) as usize;
            ledger.entries.remove(at);
        }
    }
    assert!(merged > 100 && fresh > 100, "{merged} {fresh}");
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
