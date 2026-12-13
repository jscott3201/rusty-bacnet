//! The storage contract on the engine every backend runs: what each call
//! does, in which order, what an open reports and what a read returns.
//! The helpers here build a small log for the other tests too.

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

pub(super) fn limits() -> LogLimits {
    LogLimits::new(CAP, CAP).unwrap()
}

/// What a storage holds, read whole: `None` for a part that is missing
/// or empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Stored {
    pub(super) slots: [Option<Vec<u8>>; 2],
    pub(super) journal: Option<Vec<u8>>,
}

/// `part`, read as a log reads it: in pieces, into a small buffer.
pub(super) fn read_part(storage: &dyn LogStorage, part: LogPart) -> Result<Vec<u8>, Error> {
    let mut octets = Vec::new();
    let mut buffer = [0; 64];
    loop {
        let read = storage.read(part, octets.len(), &mut buffer)?;
        octets.extend_from_slice(&buffer[..read]);
        if read < buffer.len() {
            return Ok(octets);
        }
    }
}

pub(super) fn read_all(storage: &dyn LogStorage) -> Stored {
    let held = |part| Some(read_part(storage, part).unwrap()).filter(|octets| !octets.is_empty());
    Stored {
        slots: [held(LogPart::Slot0), held(LogPart::Slot1)],
        journal: held(LogPart::Journal),
    }
}

/// An image written as a log writes one: begun, in parts, finished.
pub(super) fn write_image(
    storage: &dyn LogStorage,
    spare: usize,
    image: &[u8],
) -> Result<(), Error> {
    storage.begin_image(spare)?;
    for chunk in image.chunks(IMAGE_CHUNK) {
        storage.write_image(chunk)?;
    }
    storage.finish_image()
}

/// The parts a test image is written in: three for [`image`]'s 45 octets.
pub(super) const IMAGE_CHUNK: usize = 16;

pub(super) fn log() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::TREND_LOG, 7).unwrap()
}

pub(super) fn blank() -> [u8; TRANSACTIONS_OFFSET] {
    journal::new_journal(log())
}

/// What an open of a memory or fault backend reports: their files' own
/// lock keeps a second storage out.
pub(super) fn locked(lengths: LogLengths) -> LogOpened {
    LogOpened {
        lengths,
        exclusion: WriterExclusion::Locked,
    }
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

pub(super) fn judge(stored: &Stored) -> Recovered {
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

/// A storage on `files`, opened, and what it holds.
pub(super) fn open(files: &MemoryLogFiles) -> (MemoryLogStorage, Stored) {
    let storage = MemoryLogStorage::new(files.clone());
    storage.open(&blank(), limits()).unwrap();
    let stored = read_all(&storage);
    (storage, stored)
}

/// A checkpoint as a log makes one: the image, then the journal emptied.
pub(super) fn checkpoint(
    storage: &dyn LogStorage,
    spare: usize,
    generation: u64,
) -> Result<(), Error> {
    write_image(storage, spare, &image(generation))?;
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

/// A faulty storage on `files`, not yet opened.
pub(super) fn faulty(files: &MemoryLogFiles) -> (FaultyLogStorage, Faults) {
    let faults = Faults::new(files);
    let storage = FaultyLogStorage::new(&faults);
    (storage, faults)
}

/// A faulty storage on `files`, opened.
pub(super) fn faulty_open(files: &MemoryLogFiles) -> (FaultyLogStorage, Faults) {
    let (storage, faults) = faulty(files);
    storage.open(&blank(), limits()).unwrap();
    (storage, faults)
}

/// Whether `result` is one of the engine's own refusals saying `text`.
pub(super) fn is_refusal<T>(result: Result<T, Error>, text: &str) -> bool {
    match result {
        Err(Error::Persistence(error)) => {
            error.kind() == PersistenceErrorKind::BackendFailed && error.to_string().contains(text)
        }
        _ => false,
    }
}

/// Drop `storage` and open `files` afresh.
pub(super) fn open_again(storage: impl LogStorage, files: &MemoryLogFiles) -> Stored {
    drop(storage);
    open(files).1
}

#[test]
fn a_storage_is_usable_as_a_trait_object() {
    let storage: Box<dyn LogStorage> = Box::new(MemoryLogStorage::new(MemoryLogFiles::new()));
    assert_eq!(
        storage.open(&blank(), limits()).unwrap(),
        locked(LogLengths::default())
    );
}

#[test]
fn nothing_is_taken_before_the_open_and_the_open_is_taken_once() {
    let storage = MemoryLogStorage::new(MemoryLogFiles::new());
    let not_open = "not been opened";
    assert!(is_refusal(storage.append(&transaction(2)), not_open));
    assert!(is_refusal(storage.sync(), not_open));
    assert!(is_refusal(storage.cut_journal(42), not_open));
    assert!(is_refusal(storage.begin_image(0), not_open));
    assert!(is_refusal(storage.write_image(&image(1)), not_open));
    assert!(is_refusal(storage.finish_image(), not_open));
    assert!(is_refusal(storage.abandon_image(), not_open));
    assert!(is_refusal(storage.empty_journal(&mark(1)), not_open));
    assert!(is_refusal(storage.keep_damaged(CAP), not_open));
    assert!(is_refusal(
        storage.read(LogPart::Journal, 0, &mut [0; 8]),
        not_open
    ));
    // None of that was a failed call: the open finds a new log.
    storage.open(&blank(), limits()).unwrap();
    storage.append(&transaction(2)).unwrap();
    // A second open is refused, and is no failed call either.
    assert!(is_refusal(storage.open(&blank(), limits()), "opened once"));
    storage.append(&transaction(3)).unwrap();
}

#[test]
fn the_open_makes_every_name_and_synchronizes_each_and_then_the_names() {
    let files = MemoryLogFiles::new();
    let (storage, faults) = faulty(&files);
    // What it found, not what it made.
    assert_eq!(
        storage.open(&blank(), limits()).unwrap(),
        locked(LogLengths::default())
    );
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
    // Reading takes no step.
    let stored = read_all(&storage);
    assert_eq!(stored.slots, [None, None]);
    assert_eq!(stored.journal, Some(blank().to_vec()));
    assert_eq!(faults.steps(), 8);
}

#[test]
fn a_later_open_makes_only_what_is_missing_and_reports_the_lengths_it_found() {
    let files = files_at(3);
    files.set_slot(1, None);
    let journal = files.journal().unwrap().len() as u64;
    let (storage, faults) = faulty(&files);
    let found = storage.open(&blank(), limits()).unwrap();
    assert_eq!(
        found,
        locked(LogLengths {
            slots: [image(1).len() as u64, 0],
            journal
        })
    );
    let stored = read_all(&storage);
    assert_eq!(stored.slots, [Some(image(1)), None]);
    assert_eq!(judge(&stored).last, 3);
    assert_eq!(faults.trace(), ["create slot1", "sync slot1", "sync names"]);
}

#[test]
fn each_call_takes_its_steps_in_the_order_the_design_gives() {
    let files = files_at(3);
    let (storage, faults) = faulty_open(&files);
    let steps = |from: usize| faults.trace().split_off(from);
    assert_eq!(faults.steps(), 1, "{:?}", faults.trace());

    storage.append(&transaction(4)).unwrap();
    storage.append(&transaction(5)).unwrap();
    assert_eq!(steps(1), ["append journal", "append journal"]);
    storage.sync().unwrap();
    // A sync with nothing appended since the last one touches nothing.
    storage.sync().unwrap();
    assert_eq!(steps(3), ["sync journal"]);

    storage.begin_image(1).unwrap();
    assert_eq!(steps(4), ["truncate slot1"]);
    storage.write_image(&image(5)[..20]).unwrap();
    // Part of an image is not one.
    assert_eq!(judge(&read_all(&storage)).image, Some(1));
    storage.write_image(&image(5)[20..]).unwrap();
    storage.write_image(&[]).unwrap();
    assert_eq!(steps(5), ["write slot1", "write slot1"]);
    storage.finish_image().unwrap();
    assert_eq!(steps(7), ["sync slot1"]);
    assert_eq!(files.slot(1), Some(image(5)));
    assert_eq!(files.slot(0), Some(image(1)));

    storage.empty_journal(&mark(5)).unwrap();
    assert_eq!(
        steps(8),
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
        steps(11),
        [
            "append journal",
            "append journal",
            "truncate journal",
            "sync journal"
        ]
    );
    assert_eq!(judge(&open_again(storage, &files)).last, 6);
}

#[test]
fn appends_and_syncs_go_on_between_the_parts_of_an_image() {
    let files = files_at(3);
    let (storage, faults) = faulty_open(&files);
    let before = faults.steps();
    storage.begin_image(1).unwrap();
    storage.write_image(&image(3)[..20]).unwrap();
    storage.append(&transaction(4)).unwrap();
    storage.sync().unwrap();
    storage.write_image(&image(3)[20..]).unwrap();
    storage.finish_image().unwrap();
    assert_eq!(
        faults.trace().split_off(before),
        [
            "truncate slot1",
            "write slot1",
            "append journal",
            "sync journal",
            "write slot1",
            "sync slot1"
        ]
    );
    let recovered = judge(&open_again(storage, &files));
    assert_eq!((recovered.last, recovered.image), (4, Some(3)));
}

#[test]
fn an_abandoned_image_leaves_its_slot_empty_and_durably_so() {
    let files = files_at(3);
    files.set_slot(1, Some(image(1)));
    let (storage, faults) = faulty_open(&files);
    let before = faults.steps();
    // Nothing to abandon: nothing done.
    storage.abandon_image().unwrap();
    assert_eq!(faults.steps(), before);

    storage.begin_image(1).unwrap();
    storage.write_image(&image(3)[..30]).unwrap();
    storage.abandon_image().unwrap();
    assert_eq!(
        faults.trace().split_off(before),
        [
            "truncate slot1",
            "write slot1",
            "truncate slot1",
            "sync slot1"
        ]
    );
    assert_eq!(files.slot(1), Some(Vec::new()));
    assert_eq!(faults.crash_states().len(), 1);
    // The other slot and the journal are as they were, and so is the
    // storage: nothing failed.
    storage.append(&transaction(4)).unwrap();
    storage.sync().unwrap();
    // The spare is written again.
    checkpoint(&storage, 1, 4).unwrap();
    let recovered = judge(&open_again(storage, &files));
    assert_eq!((recovered.last, recovered.image_slot), (4, Some(1)));
}

#[test]
fn an_image_is_one_at_a_time_and_only_a_finished_one_lets_the_journal_be_emptied() {
    let files = files_at(2);
    let (storage, _) = open(&files);
    assert!(is_refusal(storage.write_image(&image(2)), "no image"));
    assert!(is_refusal(storage.finish_image(), "no image"));
    storage.begin_image(1).unwrap();
    assert!(is_refusal(storage.begin_image(1), "in progress"));
    assert!(is_refusal(storage.begin_image(0), "in progress"));
    assert!(is_refusal(storage.empty_journal(&mark(2)), "in progress"));
    // An image with nothing in it is not one.
    assert!(matches!(
        storage.finish_image(),
        Err(Error::InvalidArgument(_))
    ));
    storage.write_image(&image(2)).unwrap();
    storage.finish_image().unwrap();
    storage.empty_journal(&mark(2)).unwrap();
    assert_eq!(files.slot(0), Some(image(1)));
    assert_eq!(files.slot(1), Some(image(2)));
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
            let storage = MemoryLogStorage::new(files.clone());
            assert_eq!(storage.open(&blank(), limits()).unwrap().lengths.journal, 0);
            let stored = read_all(&storage);
            assert_eq!(stored.journal, None);
            assert!(judge(&stored).lost_journal());
            assert_eq!(files.journal(), lost);
            // And nothing can be appended to it; that is a refusal, so
            // the empty that mends it needs no image first.
            assert!(is_refusal(
                storage.append(&transaction(4)),
                "without its header"
            ));
        }
        let (storage, faults) = faulty_open(&files);
        let before = faults.steps();
        checkpoint(&storage, 1, 3).unwrap();
        let image = [
            "truncate slot1",
            "write slot1",
            "write slot1",
            "write slot1",
            "sync slot1",
        ];
        let empty: &[&str] = if lost.is_none() {
            &[
                "create journal",
                "write journal",
                "truncate journal",
                "sync journal",
                "sync names",
            ]
        } else {
            &["write journal", "truncate journal", "sync journal"]
        };
        assert_eq!(
            faults.trace().split_off(before),
            [&image[..], empty].concat()
        );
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
    assert_eq!(
        storage.open(&blank(), limits()).unwrap(),
        locked(LogLengths::default())
    );
    assert_eq!(files.journal(), Some(blank().to_vec()));
    assert!(faults.trace().contains(&"write journal".to_string()));
    assert!(!faults.trace().contains(&"create journal".to_string()));
}

#[test]
fn an_image_goes_to_slot_0_or_1() {
    let files = files_at(1);
    let (storage, _) = open(&files);
    assert!(matches!(
        storage.begin_image(2),
        Err(Error::InvalidArgument(_))
    ));
    assert_eq!(files.slot(0), Some(image(1)));
    assert_eq!(files.slot(1), Some(Vec::new()));
    storage.begin_image(1).unwrap();
}

#[test]
fn a_cut_lies_between_the_mark_and_the_journal_s_end() {
    let files = files_at(3);
    let whole = files.journal().unwrap().len();
    let (storage, _) = open(&files);
    for len in [0, TRANSACTIONS_OFFSET - 1, whole + 1] {
        assert!(matches!(
            storage.cut_journal(len),
            Err(Error::InvalidArgument(_))
        ));
        assert_eq!(files.journal().unwrap().len(), whole);
    }
    drop(storage);
    let (storage, faults) = faulty_open(&files);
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
fn a_cut_with_nothing_to_cut_still_covers_an_append_no_sync_has() {
    let files = files_at(3);
    let (storage, faults) = faulty_open(&files);
    storage.append(&transaction(4)).unwrap();
    let whole = files.journal().unwrap().len();
    let before = faults.steps();
    storage.cut_journal(whole).unwrap();
    // The journal is not let go with the append in doubt: a later sync
    // on a new handle could not answer for it.
    assert_eq!(faults.trace().split_off(before), ["sync journal"]);
    let states = faults.crash_states();
    assert_eq!(states.len(), 1);
    assert_eq!(states[0].files.journal().unwrap().len(), whole);
    // And the sync after it has nothing left to do.
    storage.sync().unwrap();
    assert_eq!(faults.steps(), before + 1);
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
        second.open(&blank(), limits()),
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
fn an_open_that_fails_holds_no_lock() {
    let files = MemoryLogFiles::new();
    let (storage, faults) = faulty(&files);
    faults.fail_at(4);
    assert!(storage.open(&blank(), limits()).is_err());
    assert!(!files.is_locked());
    // Nothing is open: no call is taken, and another opener gets in while
    // the first storage is still there.
    assert!(is_refusal(
        storage.append(&transaction(2)),
        "not been opened"
    ));
    let other = MemoryLogStorage::new(files.clone());
    assert_eq!(
        other.open(&blank(), limits()).unwrap(),
        locked(LogLengths::default())
    );
    drop(other);
    // The same storage may open again, and finishes what the first try
    // left undone.
    storage.open(&blank(), limits()).unwrap();
    assert!(files.is_locked());
    assert_eq!(files.journal(), Some(blank().to_vec()));
}
