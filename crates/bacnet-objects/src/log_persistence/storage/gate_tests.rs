//! What a failed call leaves, what a refused one does not, and that
//! nothing is let go with octets no sync has covered.

use bacnet_types::error::Error;

use super::tests::{
    CAP, IMAGE_CHUNK, blank, faulty_open, files_at, image, is_refusal, judge, limits, mark, open,
    open_again, read_all, transaction, write_image,
};
use super::*;
use crate::snapshot::journal::Tail;

/// One call on an opened storage, for the failure tests.
type Call = (&'static str, fn(&dyn LogStorage) -> Result<(), Error>);

/// Every call that changes a slot or the journal.
const CALLS: [Call; 8] = [
    ("append", |storage| storage.append(&transaction(5))),
    ("sync", |storage| {
        storage.append(&transaction(5))?;
        storage.sync()
    }),
    ("cut", |storage| storage.cut_journal(TRANSACTIONS_OFFSET)),
    ("cut nothing", |storage| {
        storage.append(&transaction(5))?;
        let whole = files_at(4).journal().unwrap().len() + transaction(5).len();
        storage.cut_journal(whole)
    }),
    ("begin image", |storage| storage.begin_image(1)),
    ("image", |storage| write_image(storage, 1, &image(4))),
    ("abandon", |storage| {
        storage.begin_image(1)?;
        storage.write_image(&image(4)[..IMAGE_CHUNK])?;
        storage.abandon_image()
    }),
    ("empty", |storage| storage.empty_journal(&mark(1))),
];

#[test]
fn a_call_that_fails_at_any_step_refuses_appends_until_an_image_and_then_an_empty() {
    for (name, call) in CALLS {
        // How many steps the call takes when nothing fails.
        let (storage, faults) = faulty_open(&files_at(4));
        let first = faults.steps();
        call(&storage).unwrap();
        let steps = faults.steps() - first;
        assert!(steps > 0, "{name}");
        drop(storage);

        for failing in 0..steps {
            let files = files_at(4);
            let (storage, faults) = faulty_open(&files);
            faults.fail_at(first + failing);
            assert!(call(&storage).is_err(), "{name} step {failing}");

            let context = format!("{name} failed at step {failing}");
            assert!(
                is_refusal(storage.append(&transaction(6)), "takes no append"),
                "{context}"
            );
            assert!(is_refusal(storage.sync(), "takes no append"), "{context}");
            assert!(
                is_refusal(storage.cut_journal(TRANSACTIONS_OFFSET), "takes no append"),
                "{context}"
            );
            // The journal is not emptied before an image holds what it
            // held.
            let journal = files.journal();
            assert!(
                is_refusal(storage.empty_journal(&mark(9)), "only after an image"),
                "{context}"
            );
            assert_eq!(files.journal(), journal, "{context}");
            // An image that was in progress is given up: it is not the
            // one that lets the journal be emptied.
            assert!(is_refusal(storage.finish_image(), "no image"), "{context}");

            // A resync: the image, and still no append; the empty, and
            // appends again. The refused calls in between did not set it
            // back.
            write_image(&storage, 1, &image(9)).unwrap();
            assert!(
                is_refusal(storage.append(&transaction(6)), "takes no append"),
                "{context}"
            );
            assert!(is_refusal(storage.sync(), "takes no append"), "{context}");
            storage.empty_journal(&mark(9)).unwrap();
            storage.append(&transaction(10)).unwrap();
            storage.sync().unwrap();
            let recovered = judge(&open_again(storage, &files));
            assert_eq!(
                (recovered.last, recovered.damage()),
                (10, None),
                "{context}"
            );
        }
    }
}

#[test]
fn a_failure_after_the_image_asks_for_the_image_again() {
    let files = files_at(4);
    let (storage, faults) = faulty_open(&files);
    faults.fail_at(faults.steps());
    assert!(storage.append(&transaction(5)).is_err());
    write_image(&storage, 1, &image(6)).unwrap();
    // The empty fails at its sync.
    faults.fail_at(faults.steps() + 2);
    assert!(storage.empty_journal(&mark(6)).is_err());
    assert!(is_refusal(
        storage.empty_journal(&mark(6)),
        "only after an image"
    ));
    write_image(&storage, 0, &image(7)).unwrap();
    storage.empty_journal(&mark(7)).unwrap();
    storage.append(&transaction(8)).unwrap();
    storage.sync().unwrap();
    assert_eq!(judge(&open_again(storage, &files)).last, 8);
}

#[test]
fn an_image_begun_before_a_failure_does_not_open_the_gate() {
    let files = files_at(4);
    let (storage, faults) = faulty_open(&files);
    storage.begin_image(1).unwrap();
    storage.write_image(&image(4)[..IMAGE_CHUNK]).unwrap();
    // An append fails while the checkpoint's image is half written.
    faults.fail_at(faults.steps());
    assert!(storage.append(&transaction(5)).is_err());
    // The image is gone with it, and its slot is empty: what opens the
    // gate is an image of what the log holds after the failure.
    assert!(is_refusal(
        storage.write_image(&image(4)[IMAGE_CHUNK..]),
        "no image"
    ));
    assert!(is_refusal(storage.finish_image(), "no image"));
    assert_eq!(files.slot(1), Some(Vec::new()));
    assert!(is_refusal(
        storage.empty_journal(&mark(4)),
        "only after an image"
    ));
    write_image(&storage, 1, &image(6)).unwrap();
    storage.empty_journal(&mark(6)).unwrap();
    storage.append(&transaction(7)).unwrap();
    storage.sync().unwrap();
    assert_eq!(judge(&open_again(storage, &files)).last, 7);
}

/// Every call a log could get wrong, each refused without a step.
const REFUSED: [Call; 9] = [
    ("slot 5", |storage| storage.begin_image(5)),
    ("no image to write", |storage| {
        storage.write_image(&image(2))
    }),
    ("no image to finish", |storage| storage.finish_image()),
    ("an image past the limit", |storage| {
        storage.begin_image(1)?;
        let refused = storage.write_image(&vec![1; CAP + 1]);
        storage.abandon_image()?;
        refused
    }),
    ("an image of nothing", |storage| {
        storage.begin_image(1)?;
        let refused = storage.finish_image();
        storage.abandon_image()?;
        refused
    }),
    ("a second image", |storage| {
        storage.begin_image(1)?;
        let refused = storage.begin_image(0);
        storage.abandon_image()?;
        refused
    }),
    ("an append past the limit", |storage| {
        storage.append(&vec![0xFF; CAP])
    }),
    ("a cut outside the journal", |storage| {
        storage.cut_journal(CAP)
    }),
    ("a second open", |storage| {
        storage.open(&blank(), limits()).map(|_| ())
    }),
];

#[test]
fn a_refused_call_touches_nothing_and_leaves_the_storage_as_it_was() {
    for (name, call) in REFUSED {
        let files = files_at(3);
        let before = files.contents();
        let (storage, _) = open(&files);
        assert!(call(&storage).is_err(), "{name}");
        // The slots and the journal are as they were (an image begun to
        // show the refusal was abandoned, into the slot that was empty).
        let after = files.contents();
        assert_eq!(after.parts, before.parts, "{name}");
        // A caller's mistake does not wedge the log: it appends, syncs
        // and empties as before, with no image owed.
        storage.append(&transaction(4)).unwrap();
        storage.sync().unwrap();
        storage.cut_journal(files.journal().unwrap().len()).unwrap();
        write_image(&storage, 1, &image(4)).unwrap();
        storage.empty_journal(&mark(4)).unwrap();
        let recovered = judge(&open_again(storage, &files));
        assert_eq!((recovered.last, recovered.damage()), (4, None), "{name}");
    }
}

#[test]
fn a_read_or_a_copy_that_fails_is_not_a_failed_call() {
    let files = files_at(3);
    let (storage, faults) = faulty_open(&files);
    // The copy stops part way.
    faults.fail_at(faults.steps());
    assert!(storage.keep_damaged(CAP).is_err());
    assert_eq!(files.damaged(), []);
    storage.append(&transaction(4)).unwrap();
    storage.sync().unwrap();
    // A part too long to read.
    files.set_slot(1, Some(vec![1; CAP + 1]));
    assert!(storage.read(LogPart::Slot1, 0, &mut [0; 4]).is_err());
    storage.append(&transaction(5)).unwrap();
    storage.sync().unwrap();
    files.set_slot(1, Some(Vec::new()));
    assert_eq!(judge(&open_again(storage, &files)).last, 5);
}

#[test]
fn an_image_write_that_fails_leaves_the_spare_empty_and_the_other_slot_whole() {
    // The truncate, each of the three parts, and the sync.
    for failing in 0..5 {
        let files = files_at(4);
        files.set_slot(1, Some(image(1)));
        let (storage, faults) = faulty_open(&files);
        faults.fail_at(faults.steps() + failing);
        assert!(write_image(&storage, 1, &image(4)).is_err());
        assert_eq!(files.slot(0), Some(image(1)), "step {failing}");
        // Part of an image is not left where the next start would find
        // it.
        assert_eq!(files.slot(1), Some(Vec::new()), "step {failing}");
        let recovered = judge(&open_again(storage, &files));
        assert_eq!((recovered.last, recovered.damage()), (4, None));
    }
}

#[test]
fn an_append_that_fails_part_way_leaves_a_tail_the_next_start_cuts() {
    let files = files_at(4);
    let (storage, faults) = faulty_open(&files);
    faults.fail_at(faults.steps());
    assert!(storage.append(&transaction(5)).is_err());
    let recovered = judge(&open_again(storage, &files));
    assert_eq!(
        (recovered.last, recovered.replayed.tail, recovered.damage()),
        (4, Tail::Torn, None)
    );
}

#[test]
fn a_sync_that_succeeds_after_one_that_failed_proves_nothing_of_the_earlier_appends() {
    // The model's rule, which the gate exists for: were a sync taken
    // after a failed one, the appends the failed one was to cover would
    // still be in doubt.
    let files = files_at(2);
    let durable = files.journal().unwrap();
    let (storage, faults) = faulty_open(&files);
    storage.append(&transaction(3)).unwrap();
    faults.fail_at(faults.steps());
    assert!(storage.sync().is_err());
    assert!(is_refusal(storage.sync(), "takes no append"));
    let lost = |faults: &Faults| {
        faults
            .crash_states()
            .iter()
            .any(|state| state.files.journal() == Some(durable.clone()))
    };
    assert!(lost(&faults));
    // The resync's image is certain; the journal's old tail is not,
    // until the empty has cut it off.
    write_image(&storage, 1, &image(4)).unwrap();
    assert!(lost(&faults));
    assert!(
        faults
            .crash_states()
            .iter()
            .all(|state| state.files.slot(1) == Some(image(4)))
    );
    storage.empty_journal(&mark(4)).unwrap();
    let states = faults.crash_states();
    assert_eq!(states.len(), 1);
    assert_eq!(judge(&read_all(&storage)).last, 4);
    assert_eq!(states[0].files.journal(), files.journal());
}

#[test]
fn a_crashed_storage_takes_no_step() {
    let files = files_at(2);
    let (storage, faults) = faulty_open(&files);
    faults.crash_at(faults.steps());
    assert!(storage.append(&transaction(3)).is_err());
    assert!(faults.crashed());
    assert!(write_image(&storage, 1, &image(3)).is_err());
    assert!(storage.read(LogPart::Journal, 0, &mut [0; 4]).is_err());
    assert_eq!(files.journal(), files_at(2).journal());
    assert_eq!(files.slot(1), Some(Vec::new()));
}
