//! The family's policy (#2921 part 2, PR 5b): each switch of
//! [`Policy`], held from both sides. The three logs take the side of
//! [`Policy::AT_CADENCE`]; a family made here for the tests, of the same
//! image, takes the other side of every switch, as a log that has
//! acknowledged each record it stored does.
//!
//! The writer is driven directly, one call at a time, so nothing here
//! waits on a thread.

use std::sync::Arc;

use bacnet_types::constructed::BACnetEventLogRecord;
use bacnet_types::enums::ObjectType;
use bacnet_types::error::PersistenceError;
use bacnet_types::primitives::ObjectIdentifier;
use bytes::BytesMut;

use super::delta::{self, Delta, Pending};
use super::family::{ImageFamily, Policy};
use super::logs::{Logs, Replaying};
use super::replay::{Finding, Recovered, SlotRead, recover};
use super::{LogState, start};
use crate::log_buffer::LogRecordBuffer;
use crate::log_persistence::codec::{self, MAX_SNAPSHOT_BYTES};
use crate::log_persistence::tests::{Counted, event_record};
use crate::log_persistence::{LockPolicy, LogSnapshot, MemoryLogFiles};
use crate::log_reporting::BufferReadyReporting;
use crate::log_window::LogWindow;
use crate::snapshot::journal::{
    DamageCause, SequenceCycle, TRANSACTIONS_OFFSET, transactions_after,
};

type EventLogs = Logs<BACnetEventLogRecord>;

/// A family of the Event Log's image under another policy, with a floor
/// under its journal's hard cap.
macro_rules! family {
    ($(#[$doc:meta])* $name:ident, $floor:expr, $policy:expr) => {
        $(#[$doc])*
        struct $name;

        impl ImageFamily for $name {
            type Snapshot = LogSnapshot<BACnetEventLogRecord>;
            type Replaying = Replaying<BACnetEventLogRecord>;

            const WHAT: &'static str = EventLogs::WHAT;
            const SCHEMA_VERSION: u16 = EventLogs::SCHEMA_VERSION;
            const MAX_IMAGE_OCTETS: usize = EventLogs::MAX_IMAGE_OCTETS;
            const CYCLE: SequenceCycle = EventLogs::CYCLE;
            const MIN_HARD_CAP: usize = $floor;
            const POLICY: Policy = $policy;

            fn encode(snapshot: &Self::Snapshot) -> Result<Vec<u8>, PersistenceError> {
                EventLogs::encode(snapshot)
            }
            fn decode(
                octets: &[u8],
                object: ObjectIdentifier,
            ) -> Result<Self::Snapshot, PersistenceError> {
                EventLogs::decode(octets, object)
            }
            fn generation(snapshot: &Self::Snapshot) -> u64 {
                EventLogs::generation(snapshot)
            }
            fn set_generation(snapshot: &mut Self::Snapshot, generation: u64) {
                EventLogs::set_generation(snapshot, generation);
            }
            fn total_record_count(snapshot: &Self::Snapshot) -> u64 {
                EventLogs::total_record_count(snapshot)
            }
            fn set_total_record_count(snapshot: &mut Self::Snapshot, count: u64) {
                EventLogs::set_total_record_count(snapshot, count);
            }
            fn replaying(image: Self::Snapshot) -> Self::Replaying {
                EventLogs::replaying(image)
            }
        }
    };
}

family!(
    /// The Event Log's image under the other side of every switch.
    Acknowledged,
    0,
    Policy::ACKNOWLEDGED
);

family!(
    /// The same, but for a writer that joins queued transactions, and
    /// with room in its journal for several of the longest.
    Joining,
    16 * 1024 * 1024,
    Policy {
        one_transaction_a_change: false,
        ..Policy::ACKNOWLEDGED
    }
);

fn oid() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::EVENT_LOG, 1).unwrap()
}

fn state(buffer: &LogRecordBuffer<BACnetEventLogRecord>) -> LogState {
    LogState::of(
        buffer,
        true,
        false,
        &LogWindow::default(),
        &BufferReadyReporting::default(),
    )
}

/// The files a new log of family `F` leaves after `records` records, each
/// appended as its own transaction and synchronized.
fn journaled<F>(records: u8) -> MemoryLogFiles
where
    F: ImageFamily<Snapshot = LogSnapshot<BACnetEventLogRecord>>,
{
    let storage = Counted::new();
    let read = start::read::<F>(oid(), storage.clone(), LockPolicy::Require).unwrap();
    assert!(read.snapshot.is_none(), "a new log");
    let mut buffer = LogRecordBuffer::new(8);
    let mut handed = state(&buffer);
    let started = read
        .starting
        .finish(|| handed.snapshot(oid(), Vec::new()))
        .unwrap();
    let mut journal = started.journal;
    let mut pending = Pending::default();
    let mut scratch = BytesMut::new();
    for hour in 1..=records {
        buffer.insert_forced(event_record(hour));
        let now = state(&buffer);
        let pushed = delta::push(&handed, &now, &buffer, &mut pending, &mut scratch);
        assert_eq!(pushed, Delta::Pushed { records: 1 });
        journal.append(&pending).unwrap();
        journal.sync().unwrap();
        pending.clear();
        handed = now;
    }
    assert_eq!(storage.syncs(), u64::from(records));
    storage.files.detached()
}

/// The transactions `journal` holds whole, as (offset, length).
fn transactions(journal: &[u8]) -> Vec<(usize, usize)> {
    transactions_after(journal, 0)
        .map(|transaction| (transaction.offset(), transaction.encoded_len()))
        .collect()
}

/// `files` with the last octet of its journal's transaction `index`
/// changed: its whole checksum fails.
fn with_failed_checksum(files: &MemoryLogFiles, index: usize) -> MemoryLogFiles {
    let files = files.detached();
    let mut journal = files.journal().unwrap();
    let (offset, length) = transactions(&journal)[index];
    journal[offset + length - 1] ^= 0x55;
    files.set_journal(Some(journal));
    files
}

fn recovered<F: ImageFamily>(files: &MemoryLogFiles) -> Result<Recovered<F>, PersistenceError> {
    let slots = [files.slot(0), files.slot(1)];
    let journal = files.journal().unwrap_or_default();
    let [first, second] = &slots;
    recover::<F>(
        oid(),
        [
            SlotRead::of(first.as_deref(), MAX_SNAPSHOT_BYTES),
            SlotRead::of(second.as_deref(), MAX_SNAPSHOT_BYTES),
        ],
        Some(&journal),
    )
}

/// `no_sync_markers`, the writer's half: a family that takes markers gets
/// one after each sync, and one that takes none gets none.
#[test]
fn the_writer_appends_a_marker_after_a_sync_only_for_a_family_that_takes_them() {
    let with = journaled::<EventLogs>(3);
    assert_eq!(
        transactions(&with.journal().unwrap()).len(),
        6,
        "three records and a marker after each"
    );
    let without = journaled::<Acknowledged>(3);
    assert_eq!(
        transactions(&without.journal().unwrap()).len(),
        3,
        "three records"
    );
    for (files, what) in [(&with, "with markers"), (&without, "without")] {
        let found = recovered::<EventLogs>(files).unwrap();
        assert_eq!(found.finding, Finding::Sound, "{what}");
        assert_eq!(found.total_record_count, 3, "{what}");
    }
}

/// `no_sync_markers`, the start's half: a transaction that fails its
/// checksum with no marker after it is a hole to cut for a family that
/// takes markers, and damage for one that takes none, whose count then
/// moves past the record the later transaction shows.
#[test]
fn a_failed_checksum_with_no_marker_after_it_is_a_hole_only_where_markers_are_taken() {
    let files = with_failed_checksum(&journaled::<Acknowledged>(3), 1);
    let at = transactions(&journaled::<Acknowledged>(3).journal().unwrap())[1].0;

    let found = recovered::<EventLogs>(&files).unwrap();
    assert_eq!(found.finding, Finding::Cut(at));
    assert_eq!((found.total_record_count, found.skipped), (1, 0));

    let found = recovered::<Acknowledged>(&files).unwrap();
    assert_eq!(found.finding, Finding::Damaged(DamageCause::BodyChecksum));
    assert_eq!((found.total_record_count, found.skipped), (3, 2));
    assert_eq!(found.snapshot.unwrap().records.len(), 1);
}

/// `torn_write_is_damage`: a last transaction begun and not finished is
/// cut off for a log that had not promised it, and is damage for one
/// that may have answered for it, which skips the number the torn
/// record carried.
#[test]
fn a_torn_write_is_damage_only_for_a_family_that_says_so() {
    let files = with_failed_checksum(&journaled::<Acknowledged>(3), 2);
    let at = transactions(&journaled::<Acknowledged>(3).journal().unwrap())[2].0;

    let found = recovered::<EventLogs>(&files).unwrap();
    assert_eq!(found.finding, Finding::Cut(at));
    assert_eq!((found.total_record_count, found.skipped), (2, 0));
    // The torn transaction's number is free: it is cut off and written
    // again.
    assert_eq!((found.last_number, found.highest_number), (3, 3));

    let found = recovered::<Acknowledged>(&files).unwrap();
    assert_eq!(found.finding, Finding::Damaged(DamageCause::TornTail));
    assert_eq!((found.total_record_count, found.skipped), (3, 1));
    // It stays in the damaged copy under its number, so the image the
    // start writes is numbered past it.
    assert_eq!((found.last_number, found.highest_number), (3, 4));
    let snapshot = found.snapshot.unwrap();
    assert_eq!(
        (snapshot.records.len(), snapshot.total_record_count),
        (2, 3)
    );
}

/// The same under a mark older than the image, where a checkpoint wrote
/// its image and not yet the mark. Whole, the journal's transactions are
/// the image's already and the journal is emptied. With the last one
/// torn, its number was never verified with its body, so nothing says
/// the image holds it: the three logs still empty the journal, and a
/// family that says a torn write is damage keeps it.
#[test]
fn a_torn_write_under_an_older_mark_is_damage_only_for_a_family_that_says_so() {
    let files = journaled::<Acknowledged>(3);
    let found = recovered::<Acknowledged>(&files).unwrap();
    let mut image = found.snapshot.unwrap();
    image.generation = found.last_number;
    let spare = usize::from(files.slot(0).is_some_and(|slot| !slot.is_empty()));
    files.set_slot(spare, Some(codec::encode(&image).unwrap()));
    for family in [
        recovered::<EventLogs>(&files).unwrap().finding,
        recovered::<Acknowledged>(&files).unwrap().finding,
    ] {
        assert_eq!(family, Finding::FinishEmpty);
    }
    let files = with_failed_checksum(&files, 2);

    let found = recovered::<EventLogs>(&files).unwrap();
    assert_eq!(found.finding, Finding::FinishEmpty);

    let found = recovered::<Acknowledged>(&files).unwrap();
    assert_eq!(found.finding, Finding::Damaged(DamageCause::TornTail));
    assert!(found.highest_number > image.generation);
    assert_eq!(found.snapshot.unwrap().records.len(), 3);
}

/// A count read out of damage moves the log's count forward only: a
/// mark for a later image whose count is more than half the cycle on
/// (behind, in numbers that come round) leaves the count where the
/// replay left it, for every family. An image under such a count would
/// not encode, and the log could not start.
#[test]
fn a_count_more_than_half_the_cycle_on_is_not_taken_from_damage() {
    use crate::snapshot::journal::{MARK_OFFSET, Mark};

    let with_mark = |total_record_count: u64| {
        let files = journaled::<Acknowledged>(3);
        let mut journal = files.journal().unwrap();
        let mark = Mark {
            generation: 9,
            total_record_count,
        }
        .encode()
        .unwrap();
        journal[MARK_OFFSET..][..mark.len()].copy_from_slice(&mark);
        files.set_journal(Some(journal));
        files
    };
    // Within reach, the mark's count is the one to go on from.
    let found = recovered::<Acknowledged>(&with_mark(40)).unwrap();
    assert_eq!(found.finding, Finding::Damaged(DamageCause::MarkAhead));
    assert_eq!((found.total_record_count, found.skipped), (40, 37));

    fn stays<F>(far: &MemoryLogFiles)
    where
        F: ImageFamily<Snapshot = LogSnapshot<BACnetEventLogRecord>>,
    {
        let found = recovered::<F>(far).unwrap();
        assert_eq!(found.finding, Finding::Damaged(DamageCause::MarkAhead));
        assert_eq!((found.total_record_count, found.skipped), (3, 0));
        assert!(codec::encode(&found.snapshot.unwrap()).is_ok());
    }
    let far = with_mark(3_000_000_000);
    stays::<Acknowledged>(&far);
    stays::<EventLogs>(&far);
}

/// The transactions a new log of family `F` stores for queued
/// transactions of about `sizes` octets each, appended and synchronized
/// in one pass. The records are octets no applier reads here.
fn stored_in_one_pass<F>(sizes: &[usize]) -> Vec<usize>
where
    F: ImageFamily<Snapshot = LogSnapshot<BACnetEventLogRecord>>,
{
    let storage = Counted::new();
    let read = start::read::<F>(oid(), storage.clone(), LockPolicy::Require).unwrap();
    let handed = state(&LogRecordBuffer::new(8));
    let started = read
        .starting
        .finish(|| handed.snapshot(oid(), Vec::new()))
        .unwrap();
    let mut journal = started.journal;
    let mut pending = Pending::default();
    let mut number = 0;
    for size in sizes {
        let mut building = pending.transaction();
        let mut left = *size;
        while left > 0 {
            let record = vec![0x0e; left.min(1024 * 1024)];
            number += 1;
            building.append(number, &record);
            left -= record.len();
        }
        building.end().unwrap();
    }
    // No checkpoint: the pass is pressed.
    journal.pass(None, &pending, true, false, &|| true).unwrap();
    let journal = storage.files.journal().unwrap();
    transactions(&journal)
        .into_iter()
        .map(|(_, length)| length)
        .collect()
}

/// A run of queued transactions is never joined into one longer than a
/// transaction may be, whatever room the journal has: two of 3 MiB are
/// two transactions, where joined they would be one of 6 MiB that the
/// codec refuses after its number was spent.
#[test]
fn queued_transactions_are_never_joined_past_one_transaction_s_limit() {
    use crate::snapshot::journal::MAX_TRANSACTION_LEN;

    const LONG: usize = 3 * 1024 * 1024;
    let stored = stored_in_one_pass::<Joining>(&[LONG, LONG]);
    assert_eq!(stored.len(), 2, "{stored:?}");
    assert!(stored.iter().all(|length| *length <= MAX_TRANSACTION_LEN));
    // Three that fit one are still joined, and a fourth starts the next.
    const SHORT: usize = 1024 * 1024;
    let stored = stored_in_one_pass::<Joining>(&[SHORT, SHORT, SHORT, LONG]);
    assert_eq!(stored.len(), 2, "{stored:?}");
    assert!(stored[0] > 3 * SHORT && stored[0] <= MAX_TRANSACTION_LEN);
}

/// `one_transaction_a_change`: a writer that ran behind joins what is
/// queued into one transaction, but not for a family whose every queued
/// transaction is one request's change.
#[test]
fn queued_transactions_are_joined_only_for_a_family_that_does_not_say_otherwise() {
    assert_eq!(stored_in_one_pass::<Joining>(&[1024, 1024, 1024]).len(), 1);
    assert_eq!(
        stored_in_one_pass::<Acknowledged>(&[1024, 1024, 1024]).len(),
        3
    );
}

/// `blank_journal_is_damage`: a journal with no header beside an image
/// is a lost journal the three logs replace with a warning (what was
/// lost was at most a cadence's worth), and damage to a family that
/// says so, whose every transaction was acknowledged.
#[test]
fn a_blank_journal_beside_an_image_is_damage_only_for_a_family_that_says_so() {
    for blank in [None, Some(Vec::new())] {
        let files = journaled::<Acknowledged>(3);
        files.set_journal(blank);

        let found = recovered::<EventLogs>(&files).unwrap();
        assert_eq!(found.finding, Finding::LostJournal);

        // The three logs' count stays where the image left it.
        assert_eq!((found.total_record_count, found.skipped), (0, 0));

        let found = recovered::<Acknowledged>(&files).unwrap();
        assert_eq!(found.finding, Finding::Damaged(DamageCause::Blank));
        // Nothing to read a later number from: the count moves by what
        // a journal under this family's hard cap (128 KiB beside so
        // short an image) has room for after its header.
        let most = (128 * 1024 - TRANSACTIONS_OFFSET as u64) / 13;
        assert_eq!((found.total_record_count, found.skipped), (most, most));
    }
    // No image either is a first open for both.
    let files = MemoryLogFiles::new();
    assert_eq!(
        recovered::<EventLogs>(&files).unwrap().finding,
        Finding::FirstOpen
    );
    assert_eq!(
        recovered::<Acknowledged>(&files).unwrap().finding,
        Finding::FirstOpen
    );
}

/// The count a blank journal moves is a number of the family's cycle:
/// near the end of 32 bits it comes round past 1, and never to 0. From
/// exactly that far before the end it ends on the last number.
#[test]
fn a_count_moved_for_a_blank_journal_comes_round_the_cycle() {
    let files = journaled::<Acknowledged>(0);
    let found = recovered::<Acknowledged>(&files).unwrap();
    let mut image = found.snapshot.unwrap();
    image.generation = 9;
    image.total_record_count = u32::MAX - 5;
    let spare = usize::from(files.slot(0).is_some_and(|slot| !slot.is_empty()));
    files.set_slot(spare, Some(codec::encode(&image).unwrap()));
    files.set_journal(None);
    let most = (128 * 1024 - TRANSACTIONS_OFFSET as u64) / 13;

    let found = recovered::<Acknowledged>(&files).unwrap();
    assert_eq!(found.finding, Finding::Damaged(DamageCause::Blank));
    assert_eq!((found.total_record_count, found.skipped), (most - 5, most));

    image.generation = 10;
    image.total_record_count = u32::MAX - u32::try_from(most).unwrap();
    files.set_slot(spare, Some(codec::encode(&image).unwrap()));
    let found = recovered::<Acknowledged>(&files).unwrap();
    assert_eq!(found.finding, Finding::Damaged(DamageCause::Blank));
    assert_eq!(
        (found.total_record_count, found.skipped),
        (u64::from(u32::MAX), most)
    );
}

/// The bound follows the longest slot, sound or not: the newest image
/// sets the journal's hard cap, and it may be the slot that fails to
/// load. A slot too long to read counts as the longest a slot may be.
#[test]
fn a_blank_journal_s_bound_follows_the_longest_slot_sound_or_not() {
    let files = journaled::<Acknowledged>(0);
    let found = recovered::<Acknowledged>(&files).unwrap();
    let mut image = found.snapshot.unwrap();
    image.generation = 9;
    let spare = usize::from(files.slot(0).is_some_and(|slot| !slot.is_empty()));
    let sound = files.slot(1 - spare).unwrap();
    files.set_journal(None);
    let bound = |hard_cap: usize| (hard_cap - TRANSACTIONS_OFFSET) as u64 / 13;

    // A newer image of 1 MiB that fails to load: its journal's hard cap
    // was twice that.
    let mut newer = codec::encode(&image).unwrap();
    newer.resize(1024 * 1024, 0);
    files.set_slot(spare, Some(newer));
    let found = recovered::<Acknowledged>(&files).unwrap();
    assert!(found.passed_over[spare].is_some(), "the newer image fails");
    assert_eq!(found.slot, Some(1 - spare));
    assert_eq!(found.finding, Finding::Damaged(DamageCause::Blank));
    let most = bound(2 * 1024 * 1024);
    assert_eq!((found.total_record_count, found.skipped), (most, most));

    // One too long to read: the longest a slot may be.
    let mut slots = [SlotRead::TooLong, SlotRead::TooLong];
    slots[1 - spare] = SlotRead::of(Some(&sound), MAX_SNAPSHOT_BYTES);
    let found = recover::<Acknowledged>(oid(), slots, Some(&[])).unwrap();
    assert_eq!(found.slot, Some(1 - spare));
    assert_eq!(found.finding, Finding::Damaged(DamageCause::Blank));
    let most = bound(MAX_SNAPSHOT_BYTES);
    assert_eq!((found.total_record_count, found.skipped), (most, most));
}

/// `over_cap_journal_refuses`: a journal too long to read is damage to
/// set aside for the three logs, and refuses the start of a family that
/// says so.
#[test]
fn a_journal_too_long_to_read_refuses_only_a_family_that_says_so() {
    let files = journaled::<Acknowledged>(1);
    let slot = files.slot(0);
    let slots = || {
        [
            SlotRead::of(slot.as_deref(), MAX_SNAPSHOT_BYTES),
            SlotRead::Empty,
        ]
    };
    let found = recover::<EventLogs>(oid(), slots(), None).unwrap();
    assert_eq!(found.finding, Finding::Damaged(DamageCause::Length));
    let error = recover::<Acknowledged>(oid(), slots(), None)
        .err()
        .expect("refused");
    assert!(
        error
            .to_string()
            .contains("is longer than a journal may be"),
        "{error}"
    );
}

/// A start of family `F` on a copy of `files` whose storage fails the
/// copy of the damaged journal: how it came out, the storage, and the
/// files as it left them.
fn start_that_cannot_copy<F>(files: &MemoryLogFiles) -> (bool, Arc<Counted>, MemoryLogFiles)
where
    F: ImageFamily<Snapshot = LogSnapshot<BACnetEventLogRecord>>,
{
    // Which step the copy is, from a start nothing fails.
    let copy_step = {
        let storage = Counted::on(&files.detached());
        let read = start::read::<F>(oid(), storage.clone(), LockPolicy::Require).unwrap();
        let snapshot = read.snapshot.clone().expect("an image");
        assert!(read.starting.finish(|| snapshot).is_ok());
        let trace = storage.faults().trace();
        trace
            .iter()
            .position(|step| step == "copy damaged")
            .unwrap_or_else(|| panic!("no copy in {trace:?}"))
    };
    let files = files.detached();
    let storage = Counted::on(&files);
    storage.arm_fail(copy_step);
    let read = start::read::<F>(oid(), storage.clone(), LockPolicy::Require).unwrap();
    assert!(read.damaged);
    let snapshot = read.snapshot.clone().expect("an image");
    let started = read.starting.finish(|| snapshot).is_ok();
    (started, storage, files)
}

/// `copy_failure_refuses`: when the copy of a damaged journal cannot be
/// kept, the three logs warn and start, writing the image that takes the
/// journal's place; a family that says so is refused, with its storage
/// closed and the slots and the journal as they were found.
#[test]
fn a_copy_that_cannot_be_kept_refuses_only_a_family_that_says_so() {
    // Damage both families read as damage: a failed transaction with a
    // marker after it, and one in a journal without markers.
    let marked = with_failed_checksum(&journaled::<EventLogs>(3), 2);
    let (started, storage, after) = start_that_cannot_copy::<EventLogs>(&marked);
    assert!(started);
    assert_eq!(after.damaged().len(), 0);
    assert_eq!(storage.images(), 1, "the image in place of the journal");
    assert_eq!(storage.closes(), 0);

    let unmarked = with_failed_checksum(&journaled::<Acknowledged>(3), 1);
    let (started, storage, after) = start_that_cannot_copy::<Acknowledged>(&unmarked);
    assert!(!started);
    assert_eq!(after.damaged().len(), 0);
    assert_eq!(storage.images(), 0);
    assert_eq!(storage.closes(), 1, "a refused start closes its storage");
    assert_eq!(after.slot(0), unmarked.slot(0));
    assert_eq!(after.slot(1), unmarked.slot(1));
    assert_eq!(after.journal(), unmarked.journal());
}

/// The cycle is the family's: the three logs' numbers run to 2^32 - 1
/// and then start again at 1, so a record numbered 1 follows on from an
/// image that counts 2^32 - 1 and replays.
#[test]
fn the_three_logs_number_their_records_round_32_bits() {
    use crate::log_buffer::ResidentLogRecord;
    use crate::snapshot::journal::{Entry, Mark, TransactionBuilder, new_journal};

    let buffer = LogRecordBuffer::new(8);
    let mut image = state(&buffer).snapshot(oid(), Vec::new());
    image.generation = 1;
    image.total_record_count = u32::MAX;
    let files = MemoryLogFiles::new();
    files.set_slot(0, Some(EventLogs::encode(&image).unwrap()));
    let mut journal = new_journal(oid()).to_vec();
    let mark = Mark {
        generation: 1,
        total_record_count: u64::from(u32::MAX),
    };
    let at = journal.len() - mark.encode().unwrap().len();
    journal[at..].copy_from_slice(&mark.encode().unwrap());
    let mut record = BytesMut::new();
    event_record(1).encode(&mut record).unwrap();
    let mut transaction = TransactionBuilder::after(journal, 2);
    transaction
        .push(&Entry::Append {
            sequence_number: 1,
            record: &record,
        })
        .unwrap();
    files.set_journal(Some(transaction.finish().unwrap()));

    let found = recovered::<EventLogs>(&files).unwrap();
    assert_eq!(found.finding, Finding::Sound);
    assert_eq!(found.total_record_count, 1);
    assert_eq!(found.snapshot.unwrap().records.len(), 1);
}
