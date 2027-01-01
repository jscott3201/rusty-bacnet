//! The fault model itself, and a power loss at every step of keeping a
//! damaged copy.

use alloc::collections::BTreeSet;

use super::tests::{CAP, blank, files_at, image, limits, open, transaction, write_image};
use super::*;

#[test]
fn a_copy_cut_anywhere_is_whole_or_absent_and_the_first_copy_is_never_lost() {
    // Eight copies kept already: the ninth removes the second.
    let start = || {
        let copies = (1..=8).map(|number| (number, vec![number as u8])).collect();
        MemoryLogFiles::holding(files_at(3).contents().parts, copies)
    };
    let journal = start().journal().unwrap();
    let run = |cut: Option<usize>| {
        let files = start();
        let faults = Faults::new(&files);
        let storage = FaultyLogStorage::new(&faults);
        storage.open(&blank(), limits()).unwrap();
        let first = faults.steps();
        let traced = faults.trace().len();
        if let Some(cut) = cut {
            faults.crash_at(first + cut);
        }
        let kept = storage.keep_damaged(CAP);
        (faults, kept, first, traced)
    };
    let (faults, kept, first, traced) = run(None);
    kept.unwrap();
    assert_eq!(
        faults.trace().split_off(traced),
        [
            "copy damaged",
            "place damaged",
            "sync damaged",
            "report: kept damaged copy 9",
            "remove damaged",
        ]
    );
    let steps = faults.steps() - first;
    let mut seen = BTreeSet::new();
    for cut in 0..=steps {
        let (faults, kept, ..) = run(Some(cut));
        // A removal that does not happen is no error: the copy is kept.
        assert_eq!(kept.is_err(), cut < steps - 1, "cut {cut}");
        for state in faults.crash_states() {
            let copies = state.files.damaged();
            // The first copy is there, every copy is whole, and none of
            // the eight went before the ninth was in place.
            assert_eq!(copies[0], (1, vec![1]), "cut {cut}");
            for (number, octets) in &copies {
                let whole = if *number == 9 {
                    journal.clone()
                } else {
                    vec![*number as u8]
                };
                assert_eq!(*octets, whole, "cut {cut} copy {number}");
            }
            assert!(copies.len() >= 8, "cut {cut}: {copies:?}");
            // Neither the journal nor a slot was touched.
            assert_eq!(state.files.journal().unwrap(), journal);
            assert_eq!(state.files.slot(0), Some(image(1)));
            seen.insert((copies.len(), !state.files.contents().partials.is_empty()));

            // The next keep clears what the cut left and ends at eight.
            let (storage, _) = open(&state.files);
            storage.keep_damaged(CAP).unwrap();
            let copies = state.files.damaged();
            assert_eq!(copies.len(), MAX_DAMAGED_COPIES, "cut {cut}");
            assert_eq!(copies[0], (1, vec![1]), "cut {cut}");
            assert!(state.files.contents().partials.is_empty(), "cut {cut}");
        }
    }
    // Eight with or without the leftover of a copy cut short, nine when
    // the cut fell between the copy and the removal, eight after it.
    assert!(seen.contains(&(8, true)), "{seen:?}");
    assert!(seen.contains(&(8, false)), "{seen:?}");
    assert!(seen.contains(&(9, false)), "{seen:?}");
}

#[test]
fn the_fault_model_keeps_what_was_synchronized_and_varies_what_was_not() {
    let files = files_at(2);
    let faults = Faults::new(&files);
    let storage = FaultyLogStorage::new(&faults);
    storage.open(&blank(), limits()).unwrap();
    let durable = files.journal().unwrap();
    assert_eq!(faults.crash_states().len(), 1);

    // An append no sync has covered: absent, whole, or in part, with or
    // without the file already lengthened.
    storage.append(&transaction(3)).unwrap();
    let whole = files.journal().unwrap();
    let journals = |faults: &Faults| -> Vec<(Vec<u8>, bool)> {
        faults
            .crash_states()
            .into_iter()
            .map(|state| (state.files.journal().unwrap(), state.hole))
            .collect()
    };
    let found = journals(&faults);
    assert!(found.contains(&(durable.clone(), false)));
    assert!(found.contains(&(whole.clone(), false)));
    assert!(found.contains(&(whole[..durable.len() + 1].to_vec(), false)));
    let mut lengthened = durable.clone();
    lengthened.resize(whole.len(), 0);
    assert!(found.contains(&(lengthened.clone(), false)));
    assert!(
        found
            .iter()
            .all(|(journal, _)| journal.starts_with(&durable))
    );

    // A second: the first may be lost, as zeros, where the second is
    // kept. That, and only that, is a hole.
    storage.append(&transaction(4)).unwrap();
    let found = journals(&faults);
    let mut holed = lengthened;
    holed.extend_from_slice(&transaction(4));
    assert!(found.contains(&(holed, true)));
    assert!(found.contains(&(files.journal().unwrap(), false)));
    for (journal, hole) in &found {
        let zeros = journal[durable.len()..]
            .iter()
            .take(transaction(3).len())
            .all(|octet| *octet == 0);
        assert!(!hole || (zeros && journal.len() >= whole.len()));
    }

    storage.sync().unwrap();
    let states = faults.crash_states();
    assert_eq!(states.len(), 1);
    assert_eq!(states[0].files.journal(), files.journal());

    // An image being written: the slot may hold the old octets, nothing,
    // part, or the new octets; never anything else that verifies.
    faults.crash_at(faults.steps() + 4);
    assert!(write_image(&storage, 1, &image(3)).is_err());
    let slots: Vec<Vec<u8>> = faults
        .crash_states()
        .into_iter()
        .map(|state| state.files.slot(1).unwrap())
        .collect();
    assert!(slots.contains(&Vec::new()));
    assert!(slots.contains(&image(3)));
    assert!(slots.contains(&image(3)[..1].to_vec()));
    assert!(slots.contains(&image(3)[..16].to_vec()));

    // A part created and not yet named may be gone.
    let fresh = MemoryLogFiles::new();
    let faults = Faults::new(&fresh);
    faults.crash_at(7);
    let storage = FaultyLogStorage::new(&faults);
    assert!(storage.open(&blank(), limits()).is_err());
    let states = faults.crash_states();
    assert!(states.iter().any(|state| state.files.journal().is_none()));
    assert!(
        states
            .iter()
            .any(|state| state.files.journal() == Some(blank().to_vec()))
    );
    assert!(states.iter().all(|state| !state.files.is_locked()));
}
