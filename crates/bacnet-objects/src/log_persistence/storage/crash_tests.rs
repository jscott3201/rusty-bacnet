//! A power loss at every step of every storage sequence a log runs, and
//! what a start then reads: always a state the design allows (§6.8 of
//! `docs/design/log-append-persistence.md`).
//!
//! Each test runs a short script of storage calls against the faulty
//! backend once per step, stopping dead before that step. For each state
//! the fault model says the loss may have left ([`Faults::crash_states`]),
//! a start chooses the newest image that verifies and replays the journal
//! leniently, as a log will. What it reaches must lie between what the
//! script had been promised was durable and what it had handed over, with
//! no damage reported, and the log must be able to go on from there.

use core::sync::atomic::{AtomicU64, Ordering};

use bacnet_types::error::Error;

use super::tests::{
    CAP, Recovered, blank, checkpoint, files_at, image, judge, mark, open, transaction,
};
use super::*;
use crate::snapshot::journal::{DamageCause, Entry, MarkState, Tail, TransactionBuilder};

/// A storage that notes what its caller has handed over and what it has
/// been told is durable, as numbers of the test log's history.
struct Promised<'a> {
    storage: &'a dyn LogStorage,
    /// The last transaction, or image generation, handed to storage.
    handed: AtomicU64,
    /// The last one a sync or an image write that returned has covered.
    synced: AtomicU64,
}

impl LogStorage for Promised<'_> {
    fn load(
        &self,
        blank_journal: &[u8; TRANSACTIONS_OFFSET],
        max_len: usize,
    ) -> Result<StoredLog, Error> {
        self.storage.load(blank_journal, max_len)
    }

    fn append(&self, transactions: &[u8]) -> Result<(), Error> {
        // The transaction's number follows its length.
        let number = u64::from_be_bytes(transactions[4..12].try_into().unwrap());
        self.handed.store(number, Ordering::Relaxed);
        self.storage.append(transactions)
    }

    fn sync(&self) -> Result<(), Error> {
        self.storage.sync()?;
        self.synced
            .store(self.handed.load(Ordering::Relaxed), Ordering::Relaxed);
        Ok(())
    }

    fn cut_journal(&self, len: usize) -> Result<(), Error> {
        self.storage.cut_journal(len)
    }

    fn write_image(&self, spare: usize, octets: &[u8]) -> Result<(), Error> {
        let generation = u64::from_be_bytes(octets[9..17].try_into().unwrap());
        self.handed.fetch_max(generation, Ordering::Relaxed);
        self.storage.write_image(spare, octets)?;
        self.synced.store(generation, Ordering::Relaxed);
        Ok(())
    }

    fn empty_journal(&self, mark: &[u8; MARK_LEN]) -> Result<(), Error> {
        self.storage.empty_journal(mark)
    }

    fn keep_damaged(&self) -> Result<(), Error> {
        self.storage.keep_damaged()
    }
}

type Script = fn(&dyn LogStorage) -> Result<(), Error>;

struct Scenario {
    name: &'static str,
    /// The files before the script, all of them durable.
    start: fn() -> MemoryLogFiles,
    /// The state those files hold.
    at: u64,
    /// A step that fails once, as part of the scenario.
    fail_at: Option<usize>,
    /// The start state has an image and no journal, which reads as a lost
    /// journal until the script's empty has made a new one.
    journal_lost: bool,
    script: Script,
}

/// Go on from a recovered state as a start does, and check the log takes
/// and keeps another transaction.
fn go_on(storage: MemoryLogStorage, recovered: &Recovered, files: &MemoryLogFiles, context: &str) {
    let mut last = recovered.last;
    let replayed = &recovered.replayed;
    match recovered.image_slot {
        // No image: the first open, again.
        None => {
            checkpoint(&storage, 0, 1).expect(context);
            last = 1;
        }
        // Damage: an image of what was recovered under a fresh number,
        // then the journal emptied.
        Some(slot) if recovered.damage().is_some() || recovered.lost_journal() => {
            last = last.max(replayed.highest_number) + 1;
            checkpoint(&storage, 1 - slot, last).expect(context);
        }
        Some(_) => {
            if matches!(replayed.tail, Tail::Torn | Tail::TornWrite) {
                storage.cut_journal(replayed.consumed).expect(context);
            }
            // A checkpoint cut short after its image: finish its empty.
            let image = recovered.image.unwrap();
            let marked = matches!(replayed.mark, MarkState::At(mark) if mark.generation == image);
            if replayed.applied == 0 && !marked {
                storage.empty_journal(&mark(image)).expect(context);
            }
        }
    }
    storage.append(&transaction(last + 1)).expect(context);
    storage.sync().expect(context);
    drop(storage);
    let (_, stored) = open(files);
    let after = judge(&stored);
    assert_eq!(
        (after.last, after.damage(), after.replayed.tail),
        (last + 1, None, Tail::Clean),
        "{context}: going on"
    );
}

/// Run the scenario with a power loss before each of its steps, and after
/// the last. Returns how many states were judged.
fn cut_everywhere(scenario: &Scenario) -> usize {
    let run = |cut: Option<usize>| {
        let files = (scenario.start)();
        let faults = Faults::new(&files);
        if let Some(step) = scenario.fail_at {
            faults.fail_at(step);
        }
        if let Some(cut) = cut {
            faults.crash_at(cut);
        }
        let storage = FaultyLogStorage::new(&faults);
        let promised = Promised {
            storage: &storage,
            handed: AtomicU64::new(scenario.at),
            synced: AtomicU64::new(scenario.at),
        };
        let outcome = (scenario.script)(&promised);
        let bounds = (
            promised.synced.load(Ordering::Relaxed),
            promised.handed.load(Ordering::Relaxed),
        );
        (faults, outcome, bounds)
    };
    let (faults, outcome, _) = run(None);
    outcome.unwrap_or_else(|error| panic!("{}: {error}", scenario.name));
    let steps = faults.steps();
    assert!(steps > 0);

    let mut judged = 0;
    for cut in 0..=steps {
        let (faults, outcome, (synced, handed)) = run(Some(cut));
        assert_eq!(outcome.is_err(), cut < steps, "{} cut {cut}", scenario.name);
        let trace = faults.trace();
        for state in faults.crash_states() {
            let context = format!(
                "{} cut before step {cut} (after {:?}), slots {:?} {:?}, journal {:?}",
                scenario.name,
                trace.last(),
                state.files.slot(0).map(|octets| octets.len()),
                state.files.slot(1).map(|octets| octets.len()),
                state.files.journal().map(|octets| octets.len()),
            );
            let (storage, stored) = open(&state.files);
            let recovered = judge(&stored);
            let replayed = &recovered.replayed;
            // Nothing promised is lost, and nothing appears that was not
            // handed over.
            assert!(
                synced <= recovered.last && recovered.last <= handed,
                "{context}: reached {}, promised {synced}, handed {handed}",
                recovered.last
            );
            // No transaction applied in part, and no number skipped.
            assert_eq!(
                replayed.replayed_record_count,
                recovered.last.saturating_sub(1),
                "{context}"
            );
            assert_eq!(
                replayed.total_record_count, replayed.replayed_record_count,
                "{context}"
            );
            // No damage, but for a header or mark that was itself being
            // written: that is reported, and loses nothing.
            match recovered.damage() {
                None => {}
                Some(DamageCause::MarkChecksum | DamageCause::Header) if state.torn_start => {}
                Some(cause) => panic!("{context}: damage {cause:?}"),
            }
            assert!(
                !recovered.lost_journal() || scenario.journal_lost,
                "{context}: an image and no journal"
            );
            go_on(storage, &recovered, &state.files, &context);
            judged += 1;
        }
    }
    judged
}

#[test]
fn a_first_open_cut_anywhere_starts_over_or_has_its_image() {
    let judged = cut_everywhere(&Scenario {
        name: "first open",
        start: MemoryLogFiles::new,
        at: 0,
        fail_at: None,
        journal_lost: false,
        script: |storage| {
            storage.load(&blank(), CAP)?;
            checkpoint(storage, 0, 1)?;
            storage.append(&transaction(2))?;
            storage.sync()
        },
    });
    assert!(judged >= 80, "{judged}");
}

#[test]
fn appends_cut_anywhere_leave_a_prefix_and_everything_synchronized() {
    let judged = cut_everywhere(&Scenario {
        name: "appends",
        start: || files_at(2),
        at: 2,
        fail_at: None,
        journal_lost: false,
        script: |storage| {
            storage.load(&blank(), CAP)?;
            storage.append(&transaction(3))?;
            storage.append(&transaction(4))?;
            storage.sync()?;
            storage.append(&transaction(5))?;
            storage.append(&transaction(6))
        },
    });
    assert!(judged >= 40, "{judged}");
}

#[test]
fn a_checkpoint_cut_anywhere_loses_nothing() {
    let judged = cut_everywhere(&Scenario {
        name: "checkpoint",
        start: || files_at(4),
        at: 4,
        fail_at: None,
        journal_lost: false,
        script: |storage| {
            storage.load(&blank(), CAP)?;
            // One append no sync has covered: the checkpoint reads it
            // back from storage and folds it in.
            storage.append(&transaction(5))?;
            assert_eq!(judge(&storage.load(&blank(), CAP)?).last, 5);
            checkpoint(storage, 1, 5)?;
            storage.append(&transaction(6))?;
            storage.sync()
        },
    });
    assert!(judged >= 100, "{judged}");
}

/// Files after a checkpoint into slot 1 at 5, and transaction 6.
fn files_after_a_checkpoint() -> MemoryLogFiles {
    let files = files_at(5);
    let (storage, _) = open(&files);
    checkpoint(&storage, 1, 5).unwrap();
    storage.append(&transaction(6)).unwrap();
    storage.sync().unwrap();
    drop(storage);
    files
}

#[test]
fn the_next_checkpoint_writes_over_the_older_image_and_loses_nothing() {
    let judged = cut_everywhere(&Scenario {
        name: "second checkpoint",
        start: files_after_a_checkpoint,
        at: 6,
        fail_at: None,
        journal_lost: false,
        script: |storage| {
            let stored = storage.load(&blank(), CAP)?;
            // Slot 1 holds the newest image: slot 0 is the spare.
            assert_eq!(judge(&stored).image_slot, Some(1));
            storage.append(&transaction(7))?;
            storage.sync()?;
            checkpoint(storage, 0, 7)?;
            storage.append(&transaction(8))
        },
    });
    assert!(judged >= 40, "{judged}");
}

#[test]
fn a_resync_after_a_failed_append_cut_anywhere_loses_nothing() {
    let judged = cut_everywhere(&Scenario {
        name: "resync",
        start: || files_at(4),
        at: 4,
        // The append: the load before it takes one step.
        fail_at: Some(1),
        journal_lost: false,
        script: |storage| {
            storage.load(&blank(), CAP)?;
            assert!(storage.append(&transaction(5)).is_err());
            // From memory, under a number above everything handed over.
            checkpoint(storage, 1, 6)?;
            storage.append(&transaction(7))?;
            storage.sync()
        },
    });
    assert!(judged >= 100, "{judged}");
}

#[test]
fn a_torn_tail_s_cut_cut_anywhere_loses_nothing() {
    let judged = cut_everywhere(&Scenario {
        name: "cut",
        start: || {
            let files = files_at(3);
            let mut journal = files.journal().unwrap();
            // A tail longer than the transaction that will follow the
            // cut: if the cut were not durable before that append, part
            // of the tail could outlive it.
            let mut long = TransactionBuilder::new(4);
            long.push(&Entry::Append {
                sequence_number: 3,
                record: &[0x33; 300],
            })
            .unwrap();
            journal.extend_from_slice(&long.finish().unwrap()[..200]);
            files.set_journal(Some(journal));
            files
        },
        at: 3,
        fail_at: None,
        journal_lost: false,
        script: |storage| {
            let recovered = judge(&storage.load(&blank(), CAP)?);
            assert_eq!(recovered.replayed.tail, Tail::Torn);
            storage.cut_journal(recovered.replayed.consumed)?;
            storage.append(&transaction(4))?;
            storage.sync()
        },
    });
    assert!(judged >= 10, "{judged}");
}

#[test]
fn a_lost_journal_s_replacement_cut_anywhere_is_whole_or_still_lost() {
    let judged = cut_everywhere(&Scenario {
        name: "lost journal",
        start: || {
            let files = files_at(3);
            files.set_journal(None);
            files
        },
        // Only the image is left.
        at: 1,
        fail_at: None,
        journal_lost: true,
        script: |storage| {
            let recovered = judge(&storage.load(&blank(), CAP)?);
            assert!(recovered.lost_journal());
            checkpoint(storage, 1, 5)?;
            storage.append(&transaction(6))?;
            storage.sync()
        },
    });
    assert!(judged >= 40, "{judged}");
}

#[test]
fn the_fault_model_keeps_what_was_synchronized_and_varies_what_was_not() {
    let files = files_at(2);
    let faults = Faults::new(&files);
    let storage = FaultyLogStorage::new(&faults);
    storage.load(&blank(), CAP).unwrap();
    let durable = files.journal().unwrap();
    assert_eq!(faults.crash_states().len(), 1);

    // An append no sync has covered: absent, whole, or in part, with or
    // without the file already lengthened.
    storage.append(&transaction(3)).unwrap();
    let whole = files.journal().unwrap();
    let journals: Vec<Vec<u8>> = faults
        .crash_states()
        .into_iter()
        .map(|state| state.files.journal().unwrap())
        .collect();
    assert!(journals.contains(&durable));
    assert!(journals.contains(&whole));
    assert!(journals.contains(&whole[..durable.len() + 1].to_vec()));
    let mut lengthened = durable.clone();
    lengthened.resize(whole.len(), 0);
    assert!(journals.contains(&lengthened));
    assert!(journals.iter().all(|journal| journal.starts_with(&durable)));

    storage.sync().unwrap();
    let states = faults.crash_states();
    assert_eq!(states.len(), 1);
    assert_eq!(states[0].files.journal(), Some(whole));

    // An image being written: the slot may hold the old octets, nothing,
    // part, or the new octets; never anything else that verifies.
    faults.crash_at(faults.steps() + 2);
    assert!(storage.write_image(1, &image(3)).is_err());
    let slots: Vec<Vec<u8>> = faults
        .crash_states()
        .into_iter()
        .map(|state| state.files.slot(1).unwrap())
        .collect();
    assert!(slots.contains(&Vec::new()));
    assert!(slots.contains(&image(3)));
    assert!(slots.contains(&image(3)[..1].to_vec()));

    // A part created and not yet named may be gone.
    let fresh = MemoryLogFiles::new();
    let faults = Faults::new(&fresh);
    faults.crash_at(7);
    let storage = FaultyLogStorage::new(&faults);
    assert!(storage.load(&blank(), CAP).is_err());
    let states = faults.crash_states();
    assert!(states.iter().any(|state| state.files.journal().is_none()));
    assert!(
        states
            .iter()
            .any(|state| state.files.journal() == Some(blank().to_vec()))
    );
    assert!(states.iter().all(|state| !state.files.is_locked()));
}
