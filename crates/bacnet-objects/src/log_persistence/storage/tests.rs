//! The storage contract on the engine every backend runs: what each call
//! does, in which order, what a load reports, and what a failed call
//! leaves. The helpers here build a small log for the crash tests too.

use bacnet_types::enums::ObjectType;
use bacnet_types::error::{Error, PersistenceErrorKind};
use bacnet_types::primitives::ObjectIdentifier;

use super::*;
use crate::durable::crc32;
use crate::snapshot::journal::{
    self, DamageCause, Entry, Head, Image, LenientReplay, Mark, MarkState, SequenceCycle, Tail,
    TransactionBuilder,
};

/// The most octets a test log's slot or journal holds.
pub(super) const CAP: usize = 4096;

pub(super) fn log() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::TREND_LOG, 7).unwrap()
}

pub(super) fn blank() -> [u8; TRANSACTIONS_OFFSET] {
    journal::new_journal(log())
}

// The test log's history. Its first image is generation 1 and holds no
// record. Transaction n, from 2 on, appends record n - 1. So a state is
// named by one number: after transaction n, or in an image of generation
// n, Total_Record_Count is n - 1.

/// Transaction `number`: it appends record `number - 1`.
pub(super) fn transaction(number: u64) -> Vec<u8> {
    let mut builder = TransactionBuilder::new(number);
    builder
        .push(&Entry::Append {
            sequence_number: number - 1,
            record: &[number as u8; 5],
        })
        .unwrap();
    builder.finish().unwrap()
}

/// A stand-in image of `generation`: a tag, the generation, some filler
/// and a CRC-32, so that part of one, or one written over another, does
/// not verify.
pub(super) fn image(generation: u64) -> Vec<u8> {
    let mut octets = b"TESTIMAGE".to_vec();
    octets.extend_from_slice(&generation.to_be_bytes());
    octets.extend(core::iter::repeat_n(generation as u8, 24));
    let checksum = crc32(&octets);
    octets.extend_from_slice(&checksum.to_be_bytes());
    octets
}

/// The generation of the stand-in image `octets` hold whole, if any.
fn image_generation(octets: &[u8]) -> Option<u64> {
    let generation = u64::from_be_bytes(octets.get(9..17)?.try_into().ok()?);
    (octets == image(generation)).then_some(generation)
}

/// The mark of the image of `generation`.
pub(super) fn mark(generation: u64) -> [u8; MARK_LEN] {
    Mark {
        generation,
        total_record_count: generation - 1,
    }
    .encode()
    .unwrap()
}

/// What a start makes of stored octets: the newest image that verifies
/// and the journal's lenient replay onto it.
#[derive(Debug)]
pub(super) struct Recovered {
    /// The state reached: the last transaction replayed, the image's
    /// generation when there was none, 0 with no image.
    pub(super) last: u64,
    /// The newest image's generation.
    pub(super) image: Option<u64>,
    /// Which slot holds it.
    pub(super) image_slot: Option<usize>,
    pub(super) replayed: journal::Replayed,
}

impl Recovered {
    pub(super) fn damage(&self) -> Option<DamageCause> {
        self.replayed.damage.map(|damage| damage.cause)
    }

    /// The journal is blank beside an image: on file storage, where the
    /// header is synchronized before any image exists, that is damage.
    pub(super) fn lost_journal(&self) -> bool {
        self.image.is_some() && self.replayed.head == Head::Blank
    }
}

pub(super) fn judge(stored: &StoredLog) -> Recovered {
    let newest = stored
        .slots
        .iter()
        .enumerate()
        .filter_map(|(slot, octets)| Some((image_generation(octets.as_deref()?)?, slot)))
        .max();
    let image = newest.map(|(generation, _)| Image {
        generation,
        total_record_count: generation - 1,
        buffer_size: 1000,
        held: (generation - 1) as u32,
    });
    let journal = stored.journal.as_deref().unwrap_or_default();
    let mut replay = LenientReplay::new(log(), journal, image, SequenceCycle::Unsigned32).unwrap();
    while replay.next_transaction().is_some() {}
    let replayed = replay.finish();
    Recovered {
        last: replayed.last_number,
        image: newest.map(|(generation, _)| generation),
        image_slot: newest.map(|(_, slot)| slot),
        replayed,
    }
}

/// A storage on `files`, loaded, and what it found.
pub(super) fn open(files: &MemoryLogFiles) -> (MemoryLogStorage, StoredLog) {
    let storage = MemoryLogStorage::new(files.clone());
    let stored = storage.load(&blank(), CAP).unwrap();
    (storage, stored)
}

/// A checkpoint as a log makes one: the image, then the journal emptied.
pub(super) fn checkpoint(
    storage: &dyn LogStorage,
    spare: usize,
    generation: u64,
) -> Result<(), Error> {
    storage.write_image(spare, &image(generation))?;
    storage.empty_journal(&mark(generation))
}

/// Files of a log opened for the first time and then taken to transaction
/// `last` (at least 1), every append synchronized.
pub(super) fn files_at(last: u64) -> MemoryLogFiles {
    let files = MemoryLogFiles::new();
    let (storage, _) = open(&files);
    checkpoint(&storage, 0, 1).unwrap();
    for number in 2..=last {
        storage.append(&transaction(number)).unwrap();
    }
    storage.sync().unwrap();
    drop(storage);
    files
}

fn faulty(files: &MemoryLogFiles) -> (FaultyLogStorage, Faults) {
    let faults = Faults::new(files);
    let storage = FaultyLogStorage::new(&faults);
    (storage, faults)
}

fn is_refusal(result: Result<(), Error>, text: &str) -> bool {
    match result {
        Err(Error::Persistence(error)) => {
            error.kind() == PersistenceErrorKind::BackendFailed && error.to_string().contains(text)
        }
        _ => false,
    }
}

#[test]
fn a_storage_is_usable_as_a_trait_object() {
    let storage: Box<dyn LogStorage> = Box::new(MemoryLogStorage::new(MemoryLogFiles::new()));
    assert_eq!(storage.load(&blank(), CAP).unwrap(), StoredLog::default());
}

#[test]
fn nothing_but_a_load_is_taken_before_the_first_load() {
    let storage = MemoryLogStorage::new(MemoryLogFiles::new());
    assert!(is_refusal(
        storage.append(&transaction(2)),
        "not been loaded"
    ));
    assert!(is_refusal(storage.sync(), "not been loaded"));
    assert!(is_refusal(storage.cut_journal(42), "not been loaded"));
    assert!(is_refusal(
        storage.write_image(0, &image(1)),
        "not been loaded"
    ));
    assert!(is_refusal(
        storage.empty_journal(&mark(1)),
        "not been loaded"
    ));
    assert!(is_refusal(storage.keep_damaged(), "not been loaded"));
    // None of that was a failed call: the first load opens it as new.
    storage.load(&blank(), CAP).unwrap();
    storage.append(&transaction(2)).unwrap();
}

#[test]
fn the_first_load_makes_every_name_and_synchronizes_each_and_then_the_names() {
    let files = MemoryLogFiles::new();
    let (storage, faults) = faulty(&files);
    let stored = storage.load(&blank(), CAP).unwrap();
    // What it found, not what it made.
    assert_eq!(stored, StoredLog::default());
    assert_eq!(
        faults.trace(),
        [
            "create slot0",
            "sync slot0",
            "create slot1",
            "sync slot1",
            "create journal",
            "write journal",
            "sync journal",
            "sync names",
        ]
    );
    assert_eq!(files.slot(0), Some(Vec::new()));
    assert_eq!(files.slot(1), Some(Vec::new()));
    assert_eq!(files.journal(), Some(blank().to_vec()));
    // A second load reads and makes nothing.
    let stored = storage.load(&blank(), CAP).unwrap();
    assert_eq!(stored.slots, [None, None]);
    assert_eq!(stored.journal, Some(blank().to_vec()));
    assert_eq!(faults.steps(), 8);
}

#[test]
fn a_later_open_makes_only_what_is_missing() {
    let files = files_at(3);
    files.set_slot(1, None);
    let (storage, faults) = faulty(&files);
    let stored = storage.load(&blank(), CAP).unwrap();
    assert_eq!(stored.slots, [Some(image(1)), None]);
    assert_eq!(judge(&stored).last, 3);
    assert_eq!(faults.trace(), ["create slot1", "sync slot1", "sync names"]);
}

#[test]
fn each_call_takes_its_steps_in_the_order_the_design_gives() {
    let files = files_at(3);
    let (storage, faults) = faulty(&files);
    storage.load(&blank(), CAP).unwrap();
    let steps = |from: usize| faults.trace().split_off(from);
    let before = faults.steps();
    assert_eq!(before, 1, "{:?}", faults.trace());

    storage.append(&transaction(4)).unwrap();
    storage.append(&transaction(5)).unwrap();
    assert_eq!(steps(1), ["append journal", "append journal"]);
    storage.sync().unwrap();
    // A sync with nothing appended since the last one touches nothing.
    storage.sync().unwrap();
    assert_eq!(steps(3), ["sync journal"]);

    storage.write_image(1, &image(5)).unwrap();
    assert_eq!(steps(4), ["truncate slot1", "write slot1", "sync slot1"]);
    assert_eq!(files.slot(1), Some(image(5)));
    assert_eq!(files.slot(0), Some(image(1)));

    storage.empty_journal(&mark(5)).unwrap();
    assert_eq!(
        steps(7),
        ["write journal", "truncate journal", "sync journal"]
    );
    let mut emptied = blank().to_vec();
    emptied[journal::MARK_OFFSET..].copy_from_slice(&mark(5));
    assert_eq!(files.journal(), Some(emptied));

    storage.append(&transaction(6)).unwrap();
    let whole = files.journal().unwrap().len();
    storage.append(&transaction(7)[..9]).unwrap();
    storage.cut_journal(whole).unwrap();
    assert_eq!(
        steps(10),
        [
            "append journal",
            "append journal",
            "truncate journal",
            "sync journal"
        ]
    );
    assert_eq!(judge(&open_again(storage, &files)).last, 6);
}

/// Drop `storage` and load `files` afresh.
fn open_again(storage: impl LogStorage, files: &MemoryLogFiles) -> StoredLog {
    drop(storage);
    open(files).1
}

#[test]
fn the_mark_goes_inside_the_first_512_octets_with_the_header() {
    let files = files_at(4);
    let (storage, _) = open(&files);
    checkpoint(&storage, 1, 4).unwrap();
    let journal = files.journal().unwrap();
    assert_eq!(journal.len(), TRANSACTIONS_OFFSET);
    assert!(journal.len() <= 512);
    assert_eq!(journal[..journal::HEADER_LEN], journal::header(log()));
    assert_eq!(journal[journal::MARK_OFFSET..], mark(4));
    let recovered = judge(&open_again(storage, &files));
    assert_eq!((recovered.last, recovered.image), (4, Some(4)));
    assert_eq!(
        recovered.replayed.mark,
        MarkState::At(Mark {
            generation: 4,
            total_record_count: 3
        })
    );
}

#[test]
fn emptying_repairs_a_journal_whose_header_was_lost() {
    let files = files_at(3);
    let mut journal = files.journal().unwrap();
    journal[..8].copy_from_slice(b"NOTALOGJ");
    files.set_journal(Some(journal));
    let (storage, stored) = open(&files);
    assert_eq!(judge(&stored).damage(), Some(DamageCause::Header));
    checkpoint(&storage, 1, 9).unwrap();
    let recovered = judge(&open_again(storage, &files));
    assert_eq!((recovered.last, recovered.damage()), (9, None));
    assert_eq!(recovered.replayed.head, Head::Written);
}

#[test]
fn a_journal_missing_beside_an_image_is_reported_at_every_start_until_it_is_emptied() {
    for lost in [None, Some(Vec::new())] {
        let files = files_at(3);
        files.set_journal(lost.clone());
        for _ in 0..2 {
            // No header is put there: the next start must read the loss
            // too, if this one ends before it has dealt with it.
            let (storage, stored) = open(&files);
            assert_eq!(stored.journal, None);
            assert!(judge(&stored).lost_journal());
            assert_eq!(files.journal(), lost);
            // And nothing can be appended to it.
            assert!(is_refusal(
                storage.append(&transaction(4)),
                "without its header"
            ));
        }
        let (storage, faults) = faulty(&files);
        storage.load(&blank(), CAP).unwrap();
        let before = faults.steps();
        checkpoint(&storage, 1, 3).unwrap();
        let made: &[&str] = if lost.is_none() {
            &[
                "truncate slot1",
                "write slot1",
                "sync slot1",
                "create journal",
                "write journal",
                "truncate journal",
                "sync journal",
                "sync names",
            ]
        } else {
            &[
                "truncate slot1",
                "write slot1",
                "sync slot1",
                "write journal",
                "truncate journal",
                "sync journal",
            ]
        };
        assert_eq!(faults.trace().split_off(before), made);
        storage.append(&transaction(4)).unwrap();
        storage.sync().unwrap();
        let recovered = judge(&open_again(storage, &files));
        assert_eq!((recovered.last, recovered.damage()), (4, None));
        assert!(!recovered.lost_journal());
    }
}

#[test]
fn a_new_log_whose_journal_was_made_and_never_filled_gets_its_header() {
    let files = MemoryLogFiles::new();
    files.set_journal(Some(Vec::new()));
    let (storage, faults) = faulty(&files);
    assert_eq!(storage.load(&blank(), CAP).unwrap(), StoredLog::default());
    assert_eq!(files.journal(), Some(blank().to_vec()));
    assert!(faults.trace().contains(&"write journal".to_string()));
    assert!(!faults.trace().contains(&"create journal".to_string()));
}

#[test]
fn a_part_past_the_cap_is_read_one_octet_past_it() {
    let files = files_at(2);
    files.set_slot(1, Some(vec![7; CAP + 500]));
    let mut journal = files.journal().unwrap();
    journal.resize(CAP + 300, 0);
    files.set_journal(Some(journal));
    let (storage, stored) = open(&files);
    assert_eq!(stored.slots[1].as_ref().unwrap().len(), CAP + 1);
    assert_eq!(stored.journal.as_ref().unwrap().len(), CAP + 1);
    // Such a journal takes nothing more until it is emptied.
    assert!(matches!(
        storage.append(&transaction(3)),
        Err(Error::LimitReached(_))
    ));
}

#[test]
fn the_journal_and_an_image_stay_within_what_a_load_reads() {
    let files = files_at(1);
    let (storage, _) = open(&files);
    let room = CAP - TRANSACTIONS_OFFSET;
    storage.append(&vec![0xFF; room]).unwrap();
    assert!(matches!(
        storage.append(&[0xFF]),
        Err(Error::LimitReached(_))
    ));
    assert_eq!(files.journal().unwrap().len(), CAP);
    assert!(matches!(
        storage.write_image(1, &vec![1; CAP + 1]),
        Err(Error::LimitReached(_))
    ));
    assert_eq!(files.slot(1), Some(Vec::new()));
    storage.write_image(1, &vec![1; CAP]).unwrap();
}

#[test]
fn an_image_goes_to_slot_0_or_1_and_holds_something() {
    let files = files_at(1);
    let (storage, _) = open(&files);
    assert!(matches!(
        storage.write_image(2, &image(2)),
        Err(Error::InvalidArgument(_))
    ));
    assert!(matches!(
        storage.write_image(1, &[]),
        Err(Error::InvalidArgument(_))
    ));
    assert_eq!(files.slot(0), Some(image(1)));
    assert_eq!(files.slot(1), Some(Vec::new()));
}

#[test]
fn a_cut_lies_between_the_mark_and_the_journal_s_end() {
    let files = files_at(3);
    let whole = files.journal().unwrap().len();
    for len in [0, TRANSACTIONS_OFFSET - 1, whole + 1] {
        let (storage, _) = open(&files);
        assert!(matches!(
            storage.cut_journal(len),
            Err(Error::InvalidArgument(_))
        ));
        assert_eq!(files.journal().unwrap().len(), whole);
    }
    let (storage, faults) = faulty(&files);
    storage.load(&blank(), CAP).unwrap();
    // A cut at the end has nothing to do.
    storage.cut_journal(whole).unwrap();
    assert_eq!(faults.steps(), 1);
    storage.cut_journal(TRANSACTIONS_OFFSET).unwrap();
    assert_eq!(files.journal().unwrap().len(), TRANSACTIONS_OFFSET);
    storage.append(&transaction(2)).unwrap();
    storage.sync().unwrap();
    assert_eq!(judge(&open_again(storage, &files)).last, 2);
}

#[test]
fn a_torn_tail_is_cut_where_replay_says_and_the_log_goes_on() {
    let files = files_at(3);
    let mut journal = files.journal().unwrap();
    journal.extend_from_slice(&transaction(4)[..11]);
    files.set_journal(Some(journal));
    let (storage, stored) = open(&files);
    let recovered = judge(&stored);
    assert_eq!((recovered.last, recovered.replayed.tail), (3, Tail::Torn));
    storage.cut_journal(recovered.replayed.consumed).unwrap();
    storage.append(&transaction(4)).unwrap();
    storage.sync().unwrap();
    let recovered = judge(&open_again(storage, &files));
    assert_eq!((recovered.last, recovered.replayed.tail), (4, Tail::Clean));
}

#[test]
fn a_second_storage_on_the_same_files_is_refused_until_the_first_is_dropped() {
    let files = MemoryLogFiles::new();
    let (first, _) = open(&files);
    assert!(files.is_locked());
    let second = MemoryLogStorage::new(files.clone());
    assert!(matches!(
        second.load(&blank(), CAP),
        Err(Error::InvalidConfig(_))
    ));
    // The refused opener changed nothing and holds nothing.
    drop(second);
    assert!(files.is_locked());
    first.append(&transaction(2)).unwrap();
    drop(first);
    assert!(!files.is_locked());
    open(&files);
}

#[test]
fn a_load_that_fails_holds_no_lock() {
    let files = MemoryLogFiles::new();
    let (storage, faults) = faulty(&files);
    faults.fail_at(4);
    assert!(storage.load(&blank(), CAP).is_err());
    assert!(!files.is_locked());
    // Nothing is open: no call is taken, and another opener gets in while
    // the first storage is still there.
    assert!(is_refusal(
        storage.append(&transaction(2)),
        "not been loaded"
    ));
    let (other, stored) = open(&files);
    assert_eq!(stored, StoredLog::default());
    drop(other);
    // The same storage may load again, and finishes what the first try
    // left undone.
    storage.load(&blank(), CAP).unwrap();
    assert!(files.is_locked());
    assert_eq!(files.journal(), Some(blank().to_vec()));
}

/// One call on a loaded storage, for the failure tests.
type Call = (&'static str, fn(&dyn LogStorage) -> Result<(), Error>);

const CALLS: [Call; 6] = [
    ("append", |storage| storage.append(&transaction(5))),
    ("sync", |storage| {
        storage.append(&transaction(5))?;
        storage.sync()
    }),
    ("cut", |storage| storage.cut_journal(TRANSACTIONS_OFFSET)),
    ("image", |storage| storage.write_image(1, &image(4))),
    ("empty", |storage| storage.empty_journal(&mark(1))),
    ("keep", |storage| storage.keep_damaged()),
];

#[test]
fn a_call_that_fails_at_any_step_refuses_appends_until_an_image_and_then_an_empty() {
    for (name, call) in CALLS {
        // How many steps the call takes when nothing fails.
        let (storage, faults) = faulty(&files_at(4));
        storage.load(&blank(), CAP).unwrap();
        let first = faults.steps();
        call(&storage).unwrap();
        let steps = faults.steps() - first;
        assert!(steps > 0, "{name}");
        drop(storage);

        for failing in 0..steps {
            let files = files_at(4);
            let (storage, faults) = faulty(&files);
            storage.load(&blank(), CAP).unwrap();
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

            // A resync: the image, and still no append; the empty, and
            // appends again. The refused calls in between did not set it
            // back.
            storage.write_image(1, &image(9)).unwrap();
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
    let (storage, faults) = faulty(&files);
    storage.load(&blank(), CAP).unwrap();
    faults.fail_at(faults.steps());
    assert!(storage.append(&transaction(5)).is_err());
    storage.write_image(1, &image(6)).unwrap();
    // The empty fails at its sync.
    faults.fail_at(faults.steps() + 2);
    assert!(storage.empty_journal(&mark(6)).is_err());
    assert!(is_refusal(
        storage.empty_journal(&mark(6)),
        "only after an image"
    ));
    storage.write_image(0, &image(7)).unwrap();
    storage.empty_journal(&mark(7)).unwrap();
    storage.append(&transaction(8)).unwrap();
    storage.sync().unwrap();
    assert_eq!(judge(&open_again(storage, &files)).last, 8);
}

#[test]
fn a_refused_argument_is_a_failed_call_too() {
    let (storage, _) = open(&files_at(2));
    assert!(storage.write_image(5, &image(2)).is_err());
    assert!(is_refusal(
        storage.append(&transaction(3)),
        "takes no append"
    ));
}

#[test]
fn an_image_write_that_fails_leaves_the_spare_empty_and_the_other_slot_whole() {
    for failing in 0..3 {
        let files = files_at(4);
        files.set_slot(1, Some(image(1)));
        let (storage, faults) = faulty(&files);
        storage.load(&blank(), CAP).unwrap();
        faults.fail_at(faults.steps() + failing);
        assert!(storage.write_image(1, &image(4)).is_err());
        assert_eq!(files.slot(0), Some(image(1)), "step {failing}");
        // Part of an image is not left where the next start would find
        // it; when the truncate itself failed, the old one stays.
        let spare = files.slot(1).unwrap();
        assert!(
            spare.is_empty() || (failing == 0 && spare == image(1)),
            "step {failing}: {spare:?}"
        );
        let recovered = judge(&open_again(storage, &files));
        assert_eq!((recovered.last, recovered.damage()), (4, None));
    }
}

#[test]
fn an_append_that_fails_part_way_leaves_a_tail_the_next_start_cuts() {
    let files = files_at(4);
    let (storage, faults) = faulty(&files);
    storage.load(&blank(), CAP).unwrap();
    faults.fail_at(faults.steps());
    assert!(storage.append(&transaction(5)).is_err());
    let recovered = judge(&open_again(storage, &files));
    assert_eq!(
        (recovered.last, recovered.replayed.tail, recovered.damage()),
        (4, Tail::Torn, None)
    );
}

#[test]
fn a_crashed_storage_takes_no_step() {
    let files = files_at(2);
    let (storage, faults) = faulty(&files);
    storage.load(&blank(), CAP).unwrap();
    faults.crash_at(faults.steps());
    assert!(storage.append(&transaction(3)).is_err());
    assert!(faults.crashed());
    assert!(storage.write_image(1, &image(3)).is_err());
    assert!(storage.load(&blank(), CAP).is_err());
    assert_eq!(files.journal(), files_at(2).journal());
    assert_eq!(files.slot(1), Some(Vec::new()));
}
