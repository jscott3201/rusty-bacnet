//! A durable log's start on what an earlier run, a 0.16 build or damage
//! left (#2921): the upgrade of a 0.16 image, a checkpoint to finish, a
//! tail to cut, a hole, damage in the middle, a lost image, a second
//! opener. Each start is also stopped dead before every step it takes,
//! and started again from every state that may leave: the log served is
//! the same.

use std::sync::Arc;

use bacnet_types::constructed::{BACnetEventLogRecord, BACnetLogMultipleRecord, BACnetLogRecord};
use bacnet_types::enums::ObjectType;
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;

use super::codec::{self, SnapshotRecord};
use super::journal_tests::{big_record, live, oid, traced_log};
use super::store::replay::Finding;
use super::tests::{Counted, recovered, settled, trend_record};
use super::*;
use crate::event_log::EventLogObject;
use crate::snapshot::journal::{self, TRANSACTIONS_OFFSET};
use crate::trend::{TrendLogMultipleObject, TrendLogObject};

fn trend_log(storage: &Arc<Counted>) -> Result<TrendLogObject, Error> {
    TrendLogObject::with_storage(1, "TL-1", 4, storage.clone())
}

/// The log a start serves from `files`, at generation 0, with what the
/// start found.
fn started(files: &MemoryLogFiles) -> (LogSnapshot<BACnetLogRecord>, Arc<Counted>) {
    let storage = Counted::on(files);
    let mut log = trend_log(&storage).expect("the log starts");
    let served = live(&mut log);
    drop(log);
    (served, storage)
}

/// Start a log on a copy of `files`; then stop that start dead before
/// each step it took, and start again from every state a power loss
/// there may leave: each of those serves what the first start served.
/// Returns that, and the files the first start left.
fn starts_the_same_however_often_it_is_cut_short(
    files: &MemoryLogFiles,
    what: &str,
) -> (LogSnapshot<BACnetLogRecord>, MemoryLogFiles) {
    let first = files.detached();
    let (served, storage) = started(&first);
    let steps = storage.faults().steps();
    for step in 0..steps {
        let cut = Counted::on(&files.detached());
        cut.arm_crash(step);
        drop(trend_log(&cut));
        for (index, state) in cut.faults().crash_states().iter().enumerate() {
            if state.torn_start {
                continue;
            }
            let (again, _) = started(&state.files);
            assert_eq!(
                again, served,
                "{what}: stopped before step {step}, state {index}"
            );
            goes_on(
                &state.files,
                false,
                &format!("{what}: stopped before step {step}, state {index}"),
            );
        }
    }
    goes_on(files, true, what);
    (served, first)
}

/// A log started on a copy of `files` goes on: what it takes and
/// synchronizes is all there at the next start, which finds the journal
/// sound and keeps no new copy; and again after a second start, with a
/// checkpoint in it when `checkpoint`. A start that left the counter
/// anywhere but where replay expects the next transaction fails here.
fn goes_on(files: &MemoryLogFiles, checkpoint: bool, what: &str) {
    let files = files.detached();
    let storage = Counted::on(&files);
    let mut hour = 10;
    let mut copies = None;
    for restart in 0..2 {
        let mut log = traced_log(&storage).expect("the log starts");
        let copies = copies.get_or_insert_with(|| files.damaged().len());
        for _ in 0..2 {
            hour += 1;
            log.add_record(trend_record(hour)).unwrap();
            settled(&mut log);
        }
        if checkpoint && restart == 1 {
            let images = storage.images();
            while storage.images() == images {
                log.add_record(big_record(hour)).unwrap();
                settled(&mut log);
            }
            log.add_record(trend_record(hour)).unwrap();
            settled(&mut log);
        }
        let expected = live(&mut log);
        drop(log);
        let found = recovered::<BACnetLogRecord>(&files, oid()).unwrap();
        assert_eq!(found.finding, Finding::Sound, "{what}, restart {restart}");
        let snapshot = found.snapshot.expect("an image");
        assert_eq!(
            (snapshot.records, snapshot.total_record_count),
            (expected.records, expected.total_record_count),
            "{what}, restart {restart}"
        );
        assert_eq!(files.damaged().len(), *copies, "{what}, restart {restart}");
    }
}

/// Files a log left after `records` small records, each synchronized.
fn files_after(records: u8) -> MemoryLogFiles {
    let storage = Counted::new();
    let mut log = traced_log(&storage).unwrap();
    for hour in 1..=records {
        log.add_record(trend_record(hour)).unwrap();
        settled(&mut log);
    }
    drop(log);
    storage.files.detached()
}

fn fixture(name: &str) -> &'static [u8] {
    match name {
        "trend_log" => include_bytes!("fixtures/trend_log.0_16.slot"),
        "trend_log_v1" => include_bytes!("fixtures/trend_log_v1.0_16.slot"),
        "described_trend_log" => include_bytes!("fixtures/described_trend_log.0_16.slot"),
        "event_log" => include_bytes!("fixtures/event_log.0_16.slot"),
        "trend_log_multiple" => include_bytes!("fixtures/trend_log_multiple.0_16.slot"),
        other => panic!("no fixture {other}"),
    }
}

/// What 0.16 does with a slot: it reads versions 1 to 3 and refuses any
/// other, without falling back to the other slot.
fn refused_by_0_16(slot: &[u8]) -> bool {
    let version = u16::from_be_bytes([slot[8], slot[9]]);
    !(1..=3).contains(&version)
}

fn generation(slot: &[u8]) -> u64 {
    u64::from_be_bytes(slot[14..22].try_into().unwrap())
}

/// Files as 0.16 left them: one image, in slot 1, and nothing else.
fn files_of_0_16(image: &[u8]) -> MemoryLogFiles {
    let files = MemoryLogFiles::new();
    files.set_slot(1, Some(image.to_vec()));
    files
}

/// §6.4 and §6.8 row 1: images 0.16 wrote, schema versions 1 to 3, are
/// written again at the first open as the version this build writes, one
/// generation on, in the other slot. The log serves what the old image
/// held; 0.16 refuses the new one, which is the newer of the two, so it
/// never falls back to its own. A start cut short anywhere does the same
/// again.
#[test]
fn a_0_16_image_is_upgraded_at_the_first_open_and_0_16_then_refuses_it() {
    for name in ["trend_log", "trend_log_v1", "described_trend_log"] {
        let old = fixture(name);
        assert!(!refused_by_0_16(old), "{name}");
        let held = codec::decode::<BACnetLogRecord>(old, oid()).unwrap();
        let files = files_of_0_16(old);
        let (served, after) = starts_the_same_however_often_it_is_cut_short(&files, name);
        let mut expected = held.clone();
        expected.generation = 0;
        assert_eq!(served, expected, "{name}");

        let new = after.slot(0).expect("the upgrade's image");
        assert!(refused_by_0_16(&new), "{name}");
        assert_eq!(generation(&new), held.generation + 1, "{name}");
        // The old image is left where it was, the older of the two.
        assert_eq!(after.slot(1).as_deref(), Some(old), "{name}");
        let journal = after.journal().expect("a journal");
        assert_eq!(journal.len(), TRANSACTIONS_OFFSET, "{name}");
        // A second start finds nothing to do.
        let found = recovered::<BACnetLogRecord>(&after, oid()).unwrap();
        assert_eq!(found.finding, Finding::Sound, "{name}");
        assert_eq!(found.slot, Some(0), "{name}");
    }
}

/// The other two families upgrade the same way.
#[test]
fn an_event_log_and_a_trend_log_multiple_upgrade_from_0_16() {
    fn upgraded<R: SnapshotRecord + PartialEq + core::fmt::Debug>(
        name: &str,
        kind: ObjectType,
        open: impl Fn(Arc<Counted>) -> bool,
    ) {
        let object = ObjectIdentifier::new(kind, 1).unwrap();
        let old = fixture(name);
        let held = codec::decode::<R>(old, object).unwrap();
        let storage = Counted::on(&files_of_0_16(old));
        assert!(open(storage.clone()), "{name}: reopened");
        let new = storage.files.slot(0).expect("the upgrade's image");
        assert!(refused_by_0_16(&new), "{name}");
        let mut stored = storage.stored::<R>(object);
        assert_eq!(stored.generation, held.generation + 1, "{name}");
        stored.generation = held.generation;
        assert_eq!(stored, held, "{name}");
    }
    upgraded::<BACnetEventLogRecord>("event_log", ObjectType::EVENT_LOG, |storage| {
        EventLogObject::with_storage(1, "EL", 4, storage)
            .unwrap()
            .reopened()
    });
    upgraded::<BACnetLogMultipleRecord>(
        "trend_log_multiple",
        ObjectType::TREND_LOG_MULTIPLE,
        |storage| {
            TrendLogMultipleObject::with_storage(1, "TLM", 4, storage)
                .unwrap()
                .reopened()
        },
    );
}

/// A new log's first open, cut short anywhere, starts again as a new log.
#[test]
fn a_first_open_cut_short_runs_again() {
    let (served, after) =
        starts_the_same_however_often_it_is_cut_short(&MemoryLogFiles::new(), "a new log");
    assert_eq!((served.total_record_count, served.records.len()), (0, 0));
    assert_eq!(generation(&after.slot(0).unwrap()), 1);
}

/// The transactions `journal` holds whole, as (offset, length).
fn transactions(journal: &[u8]) -> Vec<(usize, usize)> {
    journal::transactions_after(journal, TRANSACTIONS_OFFSET)
        .map(|transaction| (transaction.offset(), transaction.encoded_len()))
        .collect()
}

/// §6.8 row 12: a synchronized transaction that no longer verifies, with
/// the marker of its sync after it, is damage. The log starts from what
/// verified before it; Total_Record_Count moves past every record number
/// the later transactions show was given out; the journal as found is
/// kept as a numbered copy before anything is written; and the start
/// after finds nothing wrong. Cut short anywhere, the start does the same
/// again.
#[test]
fn damage_before_a_sync_marker_is_kept_as_a_copy_and_the_count_moves_on() {
    let files = files_after(6);
    let mut damaged = files.journal().unwrap();
    // Each record is a transaction and its sync's marker: the third
    // record's is the fifth transaction.
    let found = transactions(&damaged);
    assert_eq!(found.len(), 12);
    let (offset, length) = found[4];
    damaged[offset + length / 2] ^= 0x40;
    files.set_journal(Some(damaged.clone()));
    let before = recovered::<BACnetLogRecord>(&files, oid()).unwrap();
    assert!(
        matches!(before.finding, Finding::Damaged(_)),
        "{:?}",
        before.finding
    );

    let (served, after) = starts_the_same_however_often_it_is_cut_short(&files, "damage");
    // Records 1 and 2 verified; 3 to 6 are lost, and their numbers with
    // them: the two kept are the newest two of a count of six.
    assert_eq!(served.records, vec![trend_record(1), trend_record(2)]);
    assert_eq!(served.total_record_count, 6);
    assert_eq!(after.damaged(), vec![(1, damaged)]);
    assert_eq!(after.journal().unwrap().len(), TRANSACTIONS_OFFSET);
    // The image the start wrote is numbered above every transaction the
    // damaged journal held, verified or not.
    let image = after.slot(1).expect("the recovered state's image");
    assert!(generation(&image) > 13, "{}", generation(&image));
    let again = recovered::<BACnetLogRecord>(&after, oid()).unwrap();
    assert_eq!(again.finding, Finding::Sound);
    let (served_again, later) = started(&after);
    assert_eq!(served_again, served);
    assert_eq!(later.files.damaged().len(), 1);
}

/// Files a log left after three records it never synchronized: three
/// transactions and no marker.
fn files_never_synchronized() -> MemoryLogFiles {
    let storage = Counted::new();
    let mut log = traced_log(&storage).unwrap();
    log.set_commit_cadence(LogCommitCadence {
        records: 0,
        interval: core::time::Duration::ZERO,
    })
    .unwrap();
    for hour in 1..=3 {
        log.add_record(trend_record(hour)).unwrap();
        settled(&mut log);
    }
    assert_eq!(storage.syncs(), 0);
    // As a power loss leaves them: nothing more is written.
    let files = storage.files.detached();
    drop(log);
    files
}

/// The hole a file system that allocates late can leave (§14.7): an
/// unsynchronized transaction lost as zeros, a later one kept. No sync
/// marker follows, so nothing here was ever promised: the start drops
/// the journal from there, as it cuts a torn tail, with no copy and no
/// move of the count. The same for a transaction that fails its checksum.
///
/// The transaction kept after the hole has spent its number, and replay
/// takes a transaction only when it follows the one before by one: so the
/// start does not cut and append, which would leave a gap for the next
/// start to read as damage. It writes the log as an image numbered above
/// every transaction seen and empties the journal behind it, and what the
/// log then takes is all there after the next start and the one after
/// (`goes_on`, from every state a power loss during this start leaves).
#[test]
fn a_hole_or_a_failed_transaction_no_sync_covered_is_dropped_without_a_copy() {
    let files = files_never_synchronized();
    let journal = files.journal().unwrap();
    let found = transactions(&journal);
    assert_eq!(found.len(), 3);
    let (offset, length) = found[1];
    let mut hole = journal.clone();
    hole[offset..offset + length].fill(0);
    let mut flipped = journal.clone();
    flipped[offset + length - 1] ^= 1;
    for (what, octets) in [("a hole", hole), ("a failed checksum", flipped)] {
        let files = files.detached();
        files.set_journal(Some(octets));
        let found = recovered::<BACnetLogRecord>(&files, oid()).unwrap();
        assert_eq!(found.finding, Finding::Cut(offset), "{what}");
        let (served, after) = starts_the_same_however_often_it_is_cut_short(&files, what);
        assert_eq!(served.records, vec![trend_record(1)], "{what}");
        assert_eq!(served.total_record_count, 1, "{what}");
        assert_eq!(after.damaged(), vec![], "{what}");
        assert_eq!(
            after.journal().unwrap().len(),
            TRANSACTIONS_OFFSET,
            "{what}"
        );
        // Three transactions were numbered 2 to 4 after the first image.
        let again = recovered::<BACnetLogRecord>(&after, oid()).unwrap();
        assert_eq!(again.finding, Finding::Sound, "{what}");
        assert_eq!(again.image.map(|image| image.0), Some(5), "{what}");
        assert_eq!((again.last_number, again.highest_number), (5, 5), "{what}");
    }
}

/// A journal that ends inside a transaction (§6.8 rows 2 and 3) is cut
/// back to the last whole one.
#[test]
fn a_torn_tail_is_cut_off() {
    let files = files_never_synchronized();
    let journal = files.journal().unwrap();
    let (offset, length) = transactions(&journal)[2];
    for cut in [offset + 1, offset + length / 2, offset + length - 1] {
        let files = files.detached();
        files.set_journal(Some(journal[..cut].to_vec()));
        let what = format!("cut at {cut}");
        let (served, after) = starts_the_same_however_often_it_is_cut_short(&files, &what);
        assert_eq!(
            served.records,
            vec![trend_record(1), trend_record(2)],
            "{what}"
        );
        assert_eq!(after.damaged(), vec![], "{what}");
        assert_eq!(after.journal().unwrap().len(), offset, "{what}");
    }
}

/// Files a log left after a checkpoint and three records since: the
/// first image in slot 0, the checkpoint's in slot 1.
fn files_after_a_checkpoint() -> (MemoryLogFiles, LogSnapshot<BACnetLogRecord>) {
    let storage = Counted::new();
    let mut log = traced_log(&storage).unwrap();
    let mut hour = 0;
    while storage.images() < 2 {
        hour += 1;
        log.add_record(big_record(hour)).unwrap();
        settled(&mut log);
    }
    for _ in 0..3 {
        hour += 1;
        log.add_record(trend_record(hour)).unwrap();
        settled(&mut log);
    }
    let served = live(&mut log);
    drop(log);
    (storage.files.detached(), served)
}

/// §6.8 row 11: the newest image is lost, and an older one still
/// verifies. The journal follows the lost image, not that one, so nothing
/// in it applies: the log starts from the older image, its count moved
/// past the mark's and every record number the journal shows, and the
/// journal is kept as a copy.
#[test]
fn a_lost_newest_image_starts_from_the_older_one_past_every_number_given_out() {
    let (files, served) = files_after_a_checkpoint();
    let sound = recovered::<BACnetLogRecord>(&files, oid()).unwrap();
    assert_eq!((sound.finding, sound.slot), (Finding::Sound, Some(1)));
    let mut image = files.slot(1).unwrap();
    let middle = image.len() / 2;
    image[middle] ^= 0x10;
    files.set_slot(1, Some(image));
    let journal = files.journal().unwrap();

    let (started, after) = starts_the_same_however_often_it_is_cut_short(&files, "image lost");
    // The first open's image held no record.
    assert_eq!(started.records, vec![]);
    assert_eq!(started.total_record_count, served.total_record_count);
    assert_eq!(after.damaged(), vec![(1, journal)]);
    let again = recovered::<BACnetLogRecord>(&after, oid()).unwrap();
    assert_eq!(again.finding, Finding::Sound);
}

/// §6.8 rows 5 and 9: an image whose journal was never emptied behind it
/// holds every transaction there; the start finishes the empty.
#[test]
fn an_image_ahead_of_its_journal_has_the_empty_finished() {
    let (files, served) = files_after_a_checkpoint();
    // The newest image again, one generation on, as a checkpoint that
    // stopped before its mark would leave it: in the other slot, with
    // the journal still full.
    let journal = files.journal().unwrap();
    let last = journal::transactions_after(&journal, TRANSACTIONS_OFFSET)
        .map(|transaction| transaction.number())
        .last()
        .unwrap();
    let mut folded = served.clone();
    folded.generation = last;
    files.set_slot(0, Some(codec::encode(&folded).unwrap()));
    let found = recovered::<BACnetLogRecord>(&files, oid()).unwrap();
    assert_eq!(found.finding, Finding::FinishEmpty);
    let (started, after) = starts_the_same_however_often_it_is_cut_short(&files, "finish");
    assert_eq!(started, served);
    assert_eq!(after.journal().unwrap().len(), TRANSACTIONS_OFFSET);
    assert_eq!(after.damaged(), vec![]);
    // The image found is the newest still: the start wrote none, and the
    // counter stands at its number, where the next transaction follows.
    let again = recovered::<BACnetLogRecord>(&after, oid()).unwrap();
    assert_eq!(again.image.map(|image| image.0), Some(last));
    assert_eq!((again.last_number, again.highest_number), (last, last));
}

/// A journal with nothing in it beside an image that had one: the
/// records since that image are gone, which the start says, and the log
/// goes on from the image.
#[test]
fn a_blank_journal_beside_an_image_starts_from_the_image() {
    let files = files_after(3);
    files.set_journal(None);
    let found = recovered::<BACnetLogRecord>(&files, oid()).unwrap();
    assert_eq!(found.finding, Finding::LostJournal);
    let (served, after) = starts_the_same_however_often_it_is_cut_short(&files, "lost journal");
    assert_eq!(served.records, vec![]);
    assert_eq!(after.journal().unwrap().len(), TRANSACTIONS_OFFSET);
    assert_eq!(after.damaged(), vec![]);
}

/// A changed Buffer_Size goes into an image at the start, cut short or
/// not, so no replay evicts at the old size.
#[test]
fn a_changed_buffer_size_is_written_as_an_image() {
    let files = files_after(4);
    let resized = |files: &MemoryLogFiles| {
        let storage = Counted::on(files);
        let mut log = TrendLogObject::with_storage(1, "TL-1", 2, storage.clone()).unwrap();
        let served = live(&mut log);
        drop(log);
        (served, storage)
    };
    let (served, storage) = resized(&files.detached());
    assert_eq!(served.records, vec![trend_record(3), trend_record(4)]);
    assert_eq!(served.buffer_size, 2);
    let steps = storage.faults().steps();
    for step in 0..steps {
        let cut = Counted::on(&files.detached());
        cut.arm_crash(step);
        drop(TrendLogObject::with_storage(1, "TL-1", 2, cut.clone()));
        for state in cut.faults().crash_states() {
            if !state.torn_start {
                assert_eq!(
                    resized(&state.files).0,
                    served,
                    "stopped before step {step}"
                );
            }
        }
    }
}

/// §6.8 row 13: one opener. A second log on the same files is refused
/// while the first is open, and reads nothing.
#[test]
fn a_second_log_on_the_same_files_is_refused() {
    let files = MemoryLogFiles::new();
    let open = || {
        let storage = Arc::new(MemoryLogStorage::new(files.clone()));
        TrendLogObject::with_storage(1, "TL-1", 4, storage)
    };
    let first = open().unwrap();
    assert!(matches!(open(), Err(Error::InvalidConfig(_))));
    drop(first);
    open().unwrap();
}

/// A start that is refused after the storage was opened (here the files
/// are another object's) closes it: the lock is free at once, though the
/// caller still holds the storage, and that storage opens nothing more.
#[test]
fn a_start_refused_after_the_open_closes_the_storage() {
    let files = files_after(2);
    let storage = Arc::new(MemoryLogStorage::new(files.clone()));
    assert!(TrendLogObject::with_storage(2, "TL-2", 4, storage.clone()).is_err());
    assert!(!files.is_locked(), "the refused start let go of the files");
    assert!(
        TrendLogObject::with_storage(1, "TL-1", 4, storage.clone()).is_err(),
        "a closed storage is not opened again"
    );
    let again =
        TrendLogObject::with_storage(1, "TL-1", 4, Arc::new(MemoryLogStorage::new(files.clone())))
            .expect("a new storage opens them");
    assert_eq!(again.records().len(), 2);
    drop(storage);
}

/// Files whose journal carries the newest image's mark and, after it,
/// the transactions that image holds: an emptying whose first octets
/// reached storage and whose truncation did not. Returns them with the
/// log they hold.
fn files_with_a_journal_the_image_holds() -> (MemoryLogFiles, LogSnapshot<BACnetLogRecord>) {
    let storage = Counted::new();
    let mut log = traced_log(&storage).unwrap();
    let mut hour = 0;
    let mut before = Vec::new();
    while storage.images() < 2 {
        before = storage.files.journal().unwrap();
        hour += 1;
        log.add_record(big_record(hour)).unwrap();
        settled(&mut log);
    }
    let served = live(&mut log);
    drop(log);
    let files = storage.files.detached();
    let mut journal = files.journal().unwrap();
    assert_eq!(journal.len(), TRANSACTIONS_OFFSET, "emptied by the image");
    journal.extend_from_slice(&before[TRANSACTIONS_OFFSET..]);
    files.set_journal(Some(journal));
    (files, served)
}

/// Such a journal reads as sound, with nothing to apply, and the start
/// empties it.
#[test]
fn a_journal_the_image_already_holds_is_emptied() {
    let (files, served) = files_with_a_journal_the_image_holds();
    let found = recovered::<BACnetLogRecord>(&files, oid()).unwrap();
    assert_eq!(found.finding, Finding::Sound);
    assert_eq!(
        found.last_number,
        found.image.as_ref().map(|image| image.0).unwrap()
    );

    let (started, after) = starts_the_same_however_often_it_is_cut_short(&files, "held");
    assert_eq!(started, served);
    assert_eq!(after.journal().unwrap().len(), TRANSACTIONS_OFFSET);
    assert_eq!(after.damaged(), vec![]);
}

/// Left there, those transactions would take up the journal's room: a
/// journal full of them would refuse the first change that came, since a
/// checkpoint has nothing to fold while no transaction follows the
/// image. Here the journal found has room for eight octets more. The
/// first record after the start goes in as a transaction all the same,
/// and no image has to answer a refusal.
#[test]
fn the_first_change_after_a_full_journal_the_image_holds_is_not_refused() {
    use crate::snapshot::journal::{Entry, TransactionBuilder};

    let (files, _) = files_with_a_journal_the_image_holds();
    // The journal's hard cap while the image is under 64 KiB.
    let hard_cap = 2 * 64 * 1024;
    assert!(files.slot(0).unwrap().len() < 64 * 1024);
    assert!(files.slot(1).unwrap().len() < 64 * 1024);
    // Filled up with one more transaction the image holds: it carries
    // the number of the first one there.
    let mut journal = files.journal().unwrap();
    let number = journal::transactions_after(&journal, TRANSACTIONS_OFFSET)
        .next()
        .unwrap()
        .number();
    let filler = |payload: usize| {
        let mut builder = TransactionBuilder::new(number);
        builder.push(&Entry::Settings(&vec![0; payload])).unwrap();
        builder.finish().unwrap()
    };
    let room = hard_cap - 8 - journal.len();
    journal.extend_from_slice(&filler(room - filler(0).len()));
    assert_eq!(journal.len() + 8, hard_cap);
    files.set_journal(Some(journal));
    let found = recovered::<BACnetLogRecord>(&files, oid()).unwrap();
    assert_eq!(found.finding, Finding::Sound);

    let storage = Counted::on(&files);
    let mut log = trend_log(&storage).unwrap();
    assert_eq!(files.journal().unwrap().len(), TRANSACTIONS_OFFSET);
    log.add_record(trend_record(23)).unwrap();
    settled(&mut log);
    assert!(storage.appends() > 0, "the record went in as a transaction");
    assert_eq!(storage.images(), 0, "and no image had to answer a refusal");
    drop(log);
    let stored = recovered::<BACnetLogRecord>(&files, oid()).unwrap();
    assert_eq!(stored.finding, Finding::Sound);
    assert_eq!(
        stored.snapshot.unwrap().records.last(),
        Some(&trend_record(23))
    );
}

/// The same journal with a torn tail: nothing before the cut follows the
/// image either, so it is emptied, not cut.
#[test]
fn a_torn_journal_the_image_already_holds_is_emptied() {
    let (files, served) = files_with_a_journal_the_image_holds();
    let mut journal = files.journal().unwrap();
    journal.truncate(journal.len() - 3);
    files.set_journal(Some(journal));
    let found = recovered::<BACnetLogRecord>(&files, oid()).unwrap();
    assert!(
        matches!(found.finding, Finding::Cut(_)),
        "{:?}",
        found.finding
    );
    let (started, after) = starts_the_same_however_often_it_is_cut_short(&files, "held, torn");
    assert_eq!(started, served);
    assert_eq!(after.journal().unwrap().len(), TRANSACTIONS_OFFSET);
    assert_eq!(after.damaged(), vec![]);
}

/// A backend says how it keeps other writers out (maintainer decision
/// 2026-12-12, "Backend declares its exclusion"). The Trend Log, Trend
/// Log Multiple and Event Log open whatever it says, and store as usual;
/// one that keeps nobody out is warned of, never refused.
#[test]
fn the_three_logs_open_storage_whatever_exclusion_it_declares() {
    for exclusion in [
        WriterExclusion::None,
        WriterExclusion::SingleWriter,
        WriterExclusion::Locked,
    ] {
        let storage = Counted::new();
        storage.declare(exclusion);
        let mut log = trend_log(&storage).expect("a trend log opens");
        log.add_record(trend_record(1)).unwrap();
        settled(&mut log);
        drop(log);
        // Stored: the start after it serves it (after a status record of
        // its own, once it notes the restart).
        let again = live(&mut trend_log(&Counted::on(&storage.files)).unwrap());
        assert_eq!(
            again.records.first(),
            Some(&trend_record(1)),
            "{exclusion:?}"
        );

        let storage = Counted::new();
        storage.declare(exclusion);
        EventLogObject::with_storage(1, "EL-1", 4, storage.clone()).expect("an event log opens");
        let storage = Counted::new();
        storage.declare(exclusion);
        TrendLogMultipleObject::with_storage(1, "TLM-1", 4, storage.clone())
            .expect("a trend log multiple opens");
    }
}
