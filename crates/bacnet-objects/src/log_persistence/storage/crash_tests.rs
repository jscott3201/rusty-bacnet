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
//! no damage reported, and the log must be able to go on from there. An
//! image is written in three parts, so a loss falls between them too.
//!
//! One kind of state does read as damage: a *hole*, zeros where an append
//! no sync had covered was lost before a later one that was kept. Nothing
//! promised is missing from it; what a log does about it is its own
//! choice (the design's §14.7).

use alloc::collections::BTreeSet;
use core::sync::atomic::{AtomicU64, Ordering};

use bacnet_types::error::Error;

use super::tests::{
    CAP, Recovered, blank, checkpoint, files_at, image, judge, limits, mark, open, read_all,
    transaction, write_image,
};
use super::*;
use crate::snapshot::journal::{DamageCause, Entry, MarkState, Tail, TransactionBuilder};
use crate::sync::Mutex;

/// A storage that notes what its caller has handed over and what it has
/// been told is durable, as numbers of the test log's history.
struct Promised<'a> {
    storage: &'a dyn LogStorage,
    /// The last transaction, or image generation, handed to storage.
    handed: AtomicU64,
    /// The last one a sync or an image that was finished has covered.
    synced: AtomicU64,
    /// The image in progress, as far as it was handed over.
    image: Mutex<Vec<u8>>,
}

impl Promised<'_> {
    /// The generation of the image in progress, once its parts say.
    fn generation(&self) -> Option<u64> {
        let image = self.image.lock();
        Some(u64::from_be_bytes(image.get(9..17)?.try_into().ok()?))
    }
}

impl LogStorage for Promised<'_> {
    fn open(
        &self,
        blank_journal: &[u8; TRANSACTIONS_OFFSET],
        limits: LogLimits,
    ) -> Result<LogLengths, Error> {
        self.storage.open(blank_journal, limits)
    }

    fn read(&self, part: LogPart, offset: usize, buffer: &mut [u8]) -> Result<usize, Error> {
        self.storage.read(part, offset, buffer)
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

    fn begin_image(&self, spare: usize) -> Result<(), Error> {
        self.image.lock().clear();
        self.storage.begin_image(spare)
    }

    fn write_image(&self, chunk: &[u8]) -> Result<(), Error> {
        self.image.lock().extend_from_slice(chunk);
        if let Some(generation) = self.generation() {
            self.handed.fetch_max(generation, Ordering::Relaxed);
        }
        self.storage.write_image(chunk)
    }

    fn finish_image(&self) -> Result<(), Error> {
        self.storage.finish_image()?;
        self.synced
            .store(self.generation().unwrap(), Ordering::Relaxed);
        Ok(())
    }

    fn abandon_image(&self) -> Result<(), Error> {
        self.storage.abandon_image()
    }

    fn empty_journal(&self, mark: &[u8; MARK_LEN]) -> Result<(), Error> {
        self.storage.empty_journal(mark)
    }

    fn keep_damaged(&self, most: usize) -> Result<(), Error> {
        self.storage.keep_damaged(most)
    }

    fn close(&self) {
        self.storage.close();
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
    /// The start state's journal is damaged, and reads so until the
    /// script's image and empty have replaced it.
    damaged: bool,
    script: Script,
}

impl Scenario {
    /// A scenario on sound files holding state `at`.
    fn sound(name: &'static str, start: fn() -> MemoryLogFiles, at: u64, script: Script) -> Self {
        Self {
            name,
            start,
            at,
            fail_at: None,
            journal_lost: false,
            damaged: false,
            script,
        }
    }
}

/// What the cuts of one scenario came to.
struct Judged {
    /// How many states were judged.
    states: usize,
    /// What the states with a hole read as: the damage and the tail.
    holes: BTreeSet<String>,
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
        // Damage: the copy, an image of what was recovered under a fresh
        // number, then the journal emptied.
        Some(slot) if recovered.damage().is_some() || recovered.lost_journal() => {
            last = last.max(replayed.highest_number) + 1;
            storage.keep_damaged(CAP).expect(context);
            write_image(&storage, 1 - slot, &image(last)).expect(context);
            storage.empty_journal(&mark(last)).expect(context);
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
    // Nothing a copy cut short left is still there.
    assert!(files.contents().partials.is_empty(), "{context}");
}

/// Run the scenario with a power loss before each of its steps, and after
/// the last.
fn cut_everywhere(scenario: &Scenario) -> Judged {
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
            image: Mutex::new(Vec::new()),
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
    let start_journal = (scenario.start)().journal();

    let mut judged = Judged {
        states: 0,
        holes: BTreeSet::new(),
    };
    for cut in 0..=steps {
        let (faults, outcome, (synced, handed)) = run(Some(cut));
        assert_eq!(outcome.is_err(), cut < steps, "{} cut {cut}", scenario.name);
        let trace = faults.trace();
        for state in faults.crash_states() {
            let context = format!(
                "{} cut before step {cut} (after {:?}), slots {:?} {:?}, journal {:?}, hole {}",
                scenario.name,
                trace.last(),
                state.files.slot(0).map(|octets| octets.len()),
                state.files.slot(1).map(|octets| octets.len()),
                state.files.journal().map(|octets| octets.len()),
                state.hole,
            );
            // A damaged copy is the journal it was made of, whole.
            for (_, copy) in state.files.damaged() {
                assert_eq!(Some(copy), start_journal, "{context}");
            }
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
            // No transaction applied in part.
            assert_eq!(
                replayed.replayed_record_count,
                recovered.last.saturating_sub(1),
                "{context}"
            );
            if state.hole {
                judged
                    .holes
                    .insert(format!("{:?} {:?}", recovered.damage(), replayed.tail));
            } else if !scenario.damaged {
                // No number skipped, and no damage but for a header or
                // mark that was itself being written: that is reported,
                // and loses nothing.
                assert_eq!(
                    replayed.total_record_count, replayed.replayed_record_count,
                    "{context}"
                );
                match recovered.damage() {
                    None => {}
                    Some(DamageCause::MarkChecksum | DamageCause::Header) if state.torn_start => {}
                    Some(cause) => panic!("{context}: damage {cause:?}"),
                }
            }
            assert!(
                !recovered.lost_journal() || scenario.journal_lost,
                "{context}: an image and no journal"
            );
            go_on(storage, &recovered, &state.files, &context);
            judged.states += 1;
        }
    }
    judged
}

#[test]
fn a_first_open_cut_anywhere_starts_over_or_has_its_image() {
    let judged = cut_everywhere(&Scenario::sound(
        "first open",
        MemoryLogFiles::new,
        0,
        |storage| {
            storage.open(&blank(), limits())?;
            checkpoint(storage, 0, 1)?;
            storage.append(&transaction(2))?;
            storage.sync()
        },
    ));
    assert!(judged.states >= 80, "{}", judged.states);
}

#[test]
fn appends_cut_anywhere_leave_a_prefix_and_everything_synchronized() {
    let judged = cut_everywhere(&Scenario::sound(
        "appends",
        || files_at(2),
        2,
        |storage| {
            storage.open(&blank(), limits())?;
            storage.append(&transaction(3))?;
            storage.append(&transaction(4))?;
            storage.sync()?;
            storage.append(&transaction(5))?;
            storage.append(&transaction(6))?;
            storage.append(&transaction(7))
        },
    ));
    assert!(judged.states >= 40, "{}", judged.states);
    // An earlier append lost and a later one kept: zeros, then octets of
    // a transaction. With no octet of the later one arrived the zeros
    // run to the end, a torn tail like any other; with any of it there
    // they are damage, by the codec's rule that real octets follow the
    // part that failed. Either way everything synchronized is there.
    assert_eq!(
        judged.holes.into_iter().collect::<Vec<_>>(),
        ["None Torn", "Some(HeaderChecksum) Damaged"],
    );
}

#[test]
fn a_checkpoint_cut_anywhere_loses_nothing() {
    let judged = cut_everywhere(&Scenario::sound(
        "checkpoint",
        || files_at(4),
        4,
        |storage| {
            storage.open(&blank(), limits())?;
            // One append no sync has covered: the checkpoint reads it
            // back from storage and folds it in.
            storage.append(&transaction(5))?;
            assert_eq!(judge(&read_all(storage)).last, 5);
            checkpoint(storage, 1, 5)?;
            storage.append(&transaction(6))?;
            storage.sync()
        },
    ));
    assert!(judged.states >= 100, "{}", judged.states);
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
    let judged = cut_everywhere(&Scenario::sound(
        "second checkpoint",
        files_after_a_checkpoint,
        6,
        |storage| {
            storage.open(&blank(), limits())?;
            // Slot 1 holds the newest image: slot 0 is the spare.
            assert_eq!(judge(&read_all(storage)).image_slot, Some(1));
            storage.append(&transaction(7))?;
            storage.sync()?;
            checkpoint(storage, 0, 7)?;
            storage.append(&transaction(8))
        },
    ));
    assert!(judged.states >= 40, "{}", judged.states);
}

#[test]
fn a_checkpoint_abandoned_between_its_parts_cut_anywhere_loses_nothing() {
    let judged = cut_everywhere(&Scenario::sound(
        "abandoned checkpoint",
        files_after_a_checkpoint,
        6,
        |storage| {
            storage.open(&blank(), limits())?;
            storage.append(&transaction(7))?;
            storage.sync()?;
            // Over the older image in slot 0, and given up after two of
            // its three parts for an appender that will not wait.
            storage.begin_image(0)?;
            storage.write_image(&image(7)[..16])?;
            storage.write_image(&image(7)[16..32])?;
            storage.abandon_image()?;
            storage.append(&transaction(8))?;
            storage.sync()?;
            // The next one runs through, into the same spare.
            checkpoint(storage, 0, 8)?;
            storage.append(&transaction(9))
        },
    ));
    assert!(judged.states >= 100, "{}", judged.states);
}

#[test]
fn a_resync_after_a_failed_append_cut_anywhere_loses_nothing() {
    let judged = cut_everywhere(&Scenario {
        // The append: the open before it takes one step.
        fail_at: Some(1),
        ..Scenario::sound(
            "resync",
            || files_at(4),
            4,
            |storage| {
                storage.open(&blank(), limits())?;
                assert!(storage.append(&transaction(5)).is_err());
                // From memory, under a number above everything handed
                // over.
                checkpoint(storage, 1, 6)?;
                storage.append(&transaction(7))?;
                storage.sync()
            },
        )
    });
    assert!(judged.states >= 100, "{}", judged.states);
}

#[test]
fn a_resync_after_a_failed_sync_cut_anywhere_loses_nothing() {
    let judged = cut_everywhere(&Scenario {
        // The open, two appends, then the sync that fails.
        fail_at: Some(3),
        ..Scenario::sound(
            "failed sync",
            || files_at(4),
            4,
            |storage| {
                storage.open(&blank(), limits())?;
                storage.append(&transaction(5))?;
                storage.append(&transaction(6))?;
                assert!(storage.sync().is_err());
                // Nothing a later sync returns may count for those two:
                // only the image, and the journal emptied behind it.
                checkpoint(storage, 1, 7)?;
                storage.append(&transaction(8))?;
                storage.sync()
            },
        )
    });
    assert!(judged.states >= 100, "{}", judged.states);
}

/// A journal at 3 with the first 200 octets of a longer transaction 4.
fn files_with_a_torn_tail() -> MemoryLogFiles {
    let files = files_at(3);
    let mut journal = files.journal().unwrap();
    // A tail longer than the transaction that will follow the cut: if
    // the cut were not durable before that append, part of the tail
    // could outlive it.
    let mut long = TransactionBuilder::new(4);
    long.push(&Entry::Append {
        sequence_number: 3,
        record: &[0x33; 300],
    })
    .unwrap();
    journal.extend_from_slice(&long.finish().unwrap()[..200]);
    files.set_journal(Some(journal));
    files
}

#[test]
fn a_torn_tail_s_cut_cut_anywhere_loses_nothing() {
    let judged = cut_everywhere(&Scenario::sound(
        "cut",
        files_with_a_torn_tail,
        3,
        |storage| {
            storage.open(&blank(), limits())?;
            let recovered = judge(&read_all(storage));
            assert_eq!(recovered.replayed.tail, Tail::Torn);
            storage.cut_journal(recovered.replayed.consumed)?;
            storage.append(&transaction(4))?;
            storage.sync()
        },
    ));
    assert!(judged.states >= 10, "{}", judged.states);
}

#[test]
fn a_lost_journal_s_replacement_cut_anywhere_is_whole_or_still_lost() {
    let judged = cut_everywhere(&Scenario {
        journal_lost: true,
        ..Scenario::sound(
            "lost journal",
            || {
                let files = files_at(3);
                files.set_journal(None);
                files
            },
            // Only the image is left.
            1,
            |storage| {
                storage.open(&blank(), limits())?;
                assert!(judge(&read_all(storage)).lost_journal());
                checkpoint(storage, 1, 5)?;
                storage.append(&transaction(6))?;
                storage.sync()
            },
        )
    });
    assert!(judged.states >= 40, "{}", judged.states);
}

/// A journal at 4 whose transaction 3 is broken: what verifies is 2.
fn files_with_a_damaged_journal() -> MemoryLogFiles {
    let files = files_at(4);
    let mut journal = files.journal().unwrap();
    journal[TRANSACTIONS_OFFSET + transaction(2).len() + 3] ^= 0x40;
    files.set_journal(Some(journal));
    files
}

#[test]
fn a_damaged_start_cut_anywhere_keeps_what_verified_and_a_whole_copy_or_none() {
    let judged = cut_everywhere(&Scenario {
        damaged: true,
        ..Scenario::sound(
            "damaged start",
            files_with_a_damaged_journal,
            2,
            |storage| {
                storage.open(&blank(), limits())?;
                let recovered = judge(&read_all(storage));
                assert_eq!(recovered.last, 2);
                // The design's §6.5 step 5, in §14.6's order: the copy
                // first, so one that fails leaves the files as found,
                // then the recovered state as an image under a fresh
                // number, then the empty.
                let fresh = recovered.replayed.highest_number + 1;
                storage.keep_damaged(CAP)?;
                write_image(storage, 1, &image(fresh))?;
                storage.empty_journal(&mark(fresh))?;
                storage.append(&transaction(fresh + 1))?;
                storage.sync()
            },
        )
    });
    assert!(judged.states >= 40, "{}", judged.states);
}
