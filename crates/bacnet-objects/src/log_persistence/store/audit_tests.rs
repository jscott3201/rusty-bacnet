//! The Audit Log's family on the shared writer and start (#2921 part 2,
//! PR 5c): every acknowledged change is in storage whatever a power cut
//! or a failed call does, no record number is given out twice, and each
//! switch of [`Policy::ACKNOWLEDGED`](super::family::Policy) does what
//! it says for this family.
//!
//! The log's own side is not built yet, so a small one stands in for it
//! here ([`Log`]): it makes each change as one transaction, hands it to
//! the writer's pass with a sync, and serves it only when the pass comes
//! back. The writer is driven directly, one call at a time, so nothing
//! here waits on a thread.

use std::sync::Arc;

use bacnet_types::bitstring::LogStatus;
use bacnet_types::constructed::{
    BACnetAuditLogDatum, BACnetAuditLogRecord, BACnetAuditLogRecordResult, BACnetAuditNotification,
    BACnetRecipient,
};
use bacnet_types::enums::{AuditOperation, ObjectType};
use bacnet_types::error::Error;
use bacnet_types::primitives::{Date, ObjectIdentifier, Time};
use bytes::BytesMut;

use super::audit::{AuditLogs, encode_settings};
use super::delta::{Building, NotQueued, Pending};
use super::family::ImageFamily;
use super::replay::{Finding, Recovered, SlotRead, recover};
use super::start::{self, Unfinished};
use super::writer::Journal;
use crate::audit::persistence::codec;
use crate::audit::{AuditLogSnapshot, CompletedAuditReceipt, insert_receipt};
use crate::log_persistence::tests::Counted;
use crate::log_persistence::{LockPolicy, MemoryLogFiles};
use crate::snapshot::journal::{
    self, DamageCause, LogState, SequenceCycle, TRANSACTIONS_OFFSET, transactions_after,
};

fn oid() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::AUDIT_LOG, 1).unwrap()
}

fn timestamp() -> (Date, Time) {
    (
        Date {
            year: 126,
            month: 12,
            day: 12,
            day_of_week: 6,
        },
        Time {
            hour: 12,
            minute: 0,
            second: 0,
            hundredths: 0,
        },
    )
}

/// A notification record that says `id`, its comment `padding` octets
/// longer.
pub(super) fn record(id: u32, padding: usize) -> BACnetAuditLogRecord {
    let device = ObjectIdentifier::new(ObjectType::DEVICE, 7).unwrap();
    BACnetAuditLogRecord {
        timestamp: timestamp(),
        datum: BACnetAuditLogDatum::AuditNotification(BACnetAuditNotification {
            source_timestamp: None,
            target_timestamp: None,
            source_device: BACnetRecipient::Device(device),
            source_object: None,
            operation: AuditOperation::GENERAL,
            source_comment: Some(format!("{id}:{}", "x".repeat(padding))),
            target_comment: None,
            invoke_id: None,
            source_user_id: None,
            source_user_role: None,
            target_device: BACnetRecipient::Device(device),
            target_object: None,
            target_property: None,
            target_priority: None,
            target_value: None,
            current_value: None,
            result: None,
        }),
    }
}

fn status(status: LogStatus) -> BACnetAuditLogRecord {
    BACnetAuditLogRecord {
        timestamp: timestamp(),
        datum: BACnetAuditLogDatum::LogStatus(status),
    }
}

pub(super) fn encoded(record: &BACnetAuditLogRecord) -> Vec<u8> {
    let mut octets = BytesMut::new();
    codec::record_len(record, &mut octets).unwrap();
    octets.to_vec()
}

/// A new log as configured: four records, logging on.
pub(super) fn configured() -> AuditLogSnapshot {
    AuditLogSnapshot {
        object_identifier: oid(),
        generation: 1,
        capacity: 4,
        log_enable: true,
        total_record_count: 0,
        records: Vec::new(),
        completed_receipts: Vec::new(),
        description: None,
    }
}

/// One change to an Audit Log.
#[derive(Clone, Debug)]
pub(super) enum Op {
    /// A record saying this, its comment this much longer.
    Add(u32, usize),
    /// The record this far back from the newest, written again.
    Merge(usize),
    Enable(bool),
    Resize(u32),
    Describe(Option<&'static str>),
    Receipt(u8),
    Purge,
}

fn counts(state: &AuditLogSnapshot) -> LogState {
    LogState {
        buffer_size: state.capacity,
        log_enable: state.log_enable,
        total_record_count: state.total_record_count,
        ..LogState::default()
    }
}

/// Add `record` to `state` as the log does, and queue its Append.
pub(super) fn add(
    state: &mut AuditLogSnapshot,
    record: BACnetAuditLogRecord,
    building: &mut Building<'_>,
) {
    let sequence_number = SequenceCycle::Unsigned64
        .next(state.total_record_count)
        .unwrap();
    building.append(sequence_number, &encoded(&record));
    state.total_record_count = sequence_number;
    if state.capacity != 0 {
        if state.records.len() >= state.capacity as usize {
            state.records.remove(0);
        }
        state.records.push(BACnetAuditLogRecordResult {
            sequence_number,
            record,
        });
    }
}

/// Make `op` to `state` as the log does, and queue its entries.
pub(super) fn make(state: &mut AuditLogSnapshot, op: &Op, building: &mut Building<'_>) {
    match *op {
        Op::Add(id, padding) => add(state, record(id, padding), building),
        Op::Merge(back) => {
            let index = state.records.len() - 1 - back;
            let held = &mut state.records[index];
            held.record = record(1_000 + held.sequence_number as u32, 0);
            building.replace(held.sequence_number, &encoded(&held.record));
        }
        Op::Enable(on) => {
            state.log_enable = on;
            building.state(counts(state));
            let flags = if on {
                LogStatus::empty()
            } else {
                LogStatus::LOG_DISABLED
            };
            add(state, status(flags), building);
        }
        Op::Resize(size) => {
            let over = state.records.len().saturating_sub(size as usize);
            state.records.drain(..over);
            state.capacity = size;
            building.state(counts(state));
        }
        Op::Describe(text) => {
            state.description = text.map(String::from);
            building.settings(&encode_settings(text));
        }
        Op::Receipt(key) => {
            let at = 1_000 + u64::from(key);
            let receipt = CompletedAuditReceipt::new(vec![key], at).unwrap();
            insert_receipt(&mut state.completed_receipts, receipt).unwrap();
            building.receipt(at, &[key]);
        }
        Op::Purge => {
            state.records.clear();
            building.purge();
            add(state, status(LogStatus::BUFFER_PURGED), building);
        }
    }
}

/// The stand-in for the Audit Log's side.
pub(super) struct Log {
    pub(super) journal: Journal<AuditLogs>,
    /// What the log serves: every change the writer came back for.
    pub(super) served: AuditLogSnapshot,
    /// The state the last change would have left, served or not.
    attempted: AuditLogSnapshot,
    pub(super) pending: Pending,
    damaged: bool,
}

impl Log {
    pub(super) fn open(storage: &Arc<Counted>) -> Result<Self, Unfinished<AuditLogs>> {
        let read = start::read::<AuditLogs>(oid(), storage.clone(), LockPolicy::Require)
            .map_err(Unfinished::Failed)?;
        Self::finish(read)
    }

    fn finish(read: start::Read<AuditLogs>) -> Result<Self, Unfinished<AuditLogs>> {
        let mut served = read.snapshot.unwrap_or_else(configured);
        served.total_record_count = read.total_record_count;
        let live = served.clone();
        let started = read.starting.finish(|| live)?;
        if let Some(written) = started.written {
            served = written;
        }
        Ok(Self {
            journal: started.journal,
            attempted: served.clone(),
            served,
            pending: Pending::default(),
            damaged: read.damaged,
        })
    }

    /// One change: queued as one transaction, appended and synchronized
    /// in one pass, and served once the pass has come back. A pass that
    /// fails leaves the log as it was, but for the record numbers the
    /// change took, which no later record gets.
    pub(super) fn change(&mut self, op: &Op) -> Result<(), Error> {
        let mut next = self.served.clone();
        let mut building = self.pending.transaction();
        make(&mut next, op, &mut building);
        building.end().unwrap();
        let result = self
            .journal
            .pass(None, &self.pending, true, false, &|| false)
            .map_err(Error::from);
        self.pending.clear();
        self.attempted = next.clone();
        match result {
            Ok(()) => self.served = next,
            Err(_) => self.served.total_record_count = next.total_record_count,
        }
        result
    }

    /// What the log's side does after a failed pass: an image of what it
    /// serves, from memory.
    fn resync(&mut self) -> Result<(), Error> {
        let image = self.served.clone();
        self.journal
            .pass(Some(image), &Pending::default(), false, false, &|| false)
            .map_err(Error::from)
    }
}

/// `state` without its generation, which is storage's own.
pub(super) fn state(state: &AuditLogSnapshot) -> AuditLogSnapshot {
    AuditLogSnapshot {
        generation: 0,
        ..state.clone()
    }
}

/// Whether `got` is `want`, its Total_Record_Count the same or further
/// on.
fn is_at_or_past(got: &AuditLogSnapshot, want: &AuditLogSnapshot) -> bool {
    let mut level = state(got);
    level.total_record_count = want.total_record_count;
    level == state(want) && got.total_record_count >= want.total_record_count
}

/// The changes of the crash and failure runs: each entry kind, a record
/// pushed out, a size that shrinks and grows, and enough octets to make a
/// checkpoint due, then more after it.
pub(super) fn script() -> Vec<Op> {
    let mut ops = vec![
        Op::Add(1, 0),
        Op::Add(2, 0),
        Op::Receipt(1),
        Op::Merge(0),
        Op::Describe(Some("first floor")),
        Op::Add(3, 0),
        Op::Add(4, 0),
        Op::Add(5, 0),
        Op::Merge(2),
        Op::Enable(false),
        Op::Resize(2),
        Op::Resize(4),
        Op::Enable(true),
        Op::Receipt(2),
        Op::Purge,
    ];
    ops.extend((0..18).map(|id| Op::Add(100 + id, 4096)));
    ops.extend([Op::Describe(None), Op::Add(200, 0), Op::Merge(1)]);
    ops
}

/// Run `script` on `storage` until a call fails: the log if it opened,
/// what it had acknowledged, and what the failed change would have left.
fn run_until_failure(
    storage: &Arc<Counted>,
    script: &[Op],
) -> (Option<Log>, AuditLogSnapshot, Option<AuditLogSnapshot>) {
    let Ok(mut log) = Log::open(storage) else {
        return (None, configured(), None);
    };
    for op in script {
        let acknowledged = log.served.clone();
        if log.change(op).is_err() {
            let attempted = log.attempted.clone();
            return (Some(log), acknowledged, Some(attempted));
        }
    }
    let acknowledged = log.served.clone();
    (Some(log), acknowledged, None)
}

/// A power cut before every step of the script, in every state the cut
/// may leave the files: the restart serves every change the log had
/// acknowledged, and the change in flight whole or not at all; the next
/// record is numbered after every acknowledged one, and after the one in
/// flight if the restart serves it; and that record is itself there
/// after another restart.
#[test]
fn every_acknowledged_change_survives_a_power_cut_at_any_step() {
    let script = script();
    let steps = {
        let storage = Counted::new();
        let (log, _, failed) = run_until_failure(&storage, &script);
        assert!(log.is_some() && failed.is_none(), "the run with no fault");
        assert!(storage.images() >= 2, "the run reaches a checkpoint");
        storage.faults().steps()
    };
    for step in 0..steps {
        let storage = Counted::new();
        storage.arm_crash(step);
        let (log, acknowledged, in_flight) = run_until_failure(&storage, &script);
        drop(log);
        assert!(storage.faults().crashed(), "step {step}");
        for (index, cut) in storage.faults().crash_states().iter().enumerate() {
            let what = format!("cut before step {step}, state {index}");
            let restarted = Counted::on(&cut.files);
            let mut log = Log::open(&restarted).unwrap_or_else(|error| panic!("{what}: {error:?}"));
            let whole = in_flight
                .as_ref()
                .is_some_and(|in_flight| is_at_or_past(&log.served, in_flight));
            assert!(
                whole || is_at_or_past(&log.served, &acknowledged),
                "{what}: served {:?}, acknowledged {acknowledged:?}",
                log.served
            );
            let last = if whole {
                in_flight.as_ref().unwrap().total_record_count
            } else {
                acknowledged.total_record_count
            };
            log.change(&Op::Add(999, 0)).unwrap();
            let newest = log.served.records.last().unwrap().clone();
            assert!(newest.sequence_number > last, "{what}");
            let again = Log::open(&Counted::on(&restarted.files.detached())).unwrap();
            assert_eq!(state(&again.served), state(&log.served), "{what}");
            assert!(!again.damaged, "{what}");
        }
    }
}

/// A failure at every step of the script, once: the change it falls on
/// is not served and its record numbers are not given out again; an
/// image from memory puts storage right, and the log goes on. What
/// storage holds at the end is what the log serves.
#[test]
fn a_failed_call_skips_the_numbers_it_took_and_an_image_from_memory_puts_storage_right() {
    let script = script();
    let steps = {
        let storage = Counted::new();
        run_until_failure(&storage, &script);
        storage.faults().steps()
    };
    for step in 0..steps {
        let storage = Counted::new();
        storage.arm_fail(step);
        // A start that failed is tried again, as an application does,
        // once it has let go of the storage.
        let mut log = match Log::open(&storage).map_err(Unfinished::into_error) {
            Ok(log) => log,
            Err(_) => Log::open(&storage).unwrap_or_else(|error| panic!("step {step}: {error:?}")),
        };
        let mut failed = 0;
        for op in &script {
            let before = log.served.clone();
            if log.change(op).is_err() {
                failed += 1;
                let mut skipped = before.clone();
                skipped.total_record_count = log.attempted.total_record_count;
                assert_eq!(log.served, skipped, "step {step}: nothing of the change");
                log.resync()
                    .unwrap_or_else(|error| panic!("step {step}: {error}"));
                // The change again, as its sender would send it.
                log.change(op)
                    .unwrap_or_else(|error| panic!("step {step}: {error}"));
                if let Some(newest) = log.served.records.last() {
                    assert!(
                        newest.sequence_number >= before.total_record_count,
                        "step {step}"
                    );
                }
            }
        }
        assert!(failed <= 1, "step {step}");
        let stored = Log::open(&Counted::on(&storage.files.detached())).unwrap();
        assert_eq!(state(&stored.served), state(&log.served), "step {step}");
        assert!(!stored.damaged, "step {step}");
    }
}

/// The files of a log after `script`, with nothing failing.
pub(super) fn files_after(script: &[Op]) -> (MemoryLogFiles, AuditLogSnapshot) {
    let storage = Counted::new();
    let (log, served, failed) = run_until_failure(&storage, script);
    assert!(log.is_some() && failed.is_none());
    (storage.files.detached(), served)
}

pub(super) fn recovered(files: &MemoryLogFiles) -> Recovered<AuditLogs> {
    let slots = [files.slot(0), files.slot(1)];
    let journal = files.journal().unwrap_or_default();
    let [first, second] = &slots;
    let most = AuditLogs::MAX_IMAGE_OCTETS;
    recover(
        oid(),
        [
            SlotRead::of(first.as_deref(), most),
            SlotRead::of(second.as_deref(), most),
        ],
        Some(&journal),
    )
    .unwrap()
}

/// The transactions `journal` holds whole, as (offset, length, number).
fn transactions(journal: &[u8]) -> Vec<(usize, usize, u64)> {
    transactions_after(journal, 0)
        .map(|transaction| {
            (
                transaction.offset(),
                transaction.encoded_len(),
                transaction.number(),
            )
        })
        .collect()
}

/// As many records as the configured log holds.
fn four_records() -> Vec<Op> {
    (1..=4).map(|id| Op::Add(id, 0)).collect()
}

/// `no_sync_markers`: each change is one transaction and one sync, and
/// nothing else is appended; a transaction that fails its checksum is
/// damage though no marker follows it.
#[test]
fn the_journal_holds_one_transaction_a_change_and_a_failed_one_is_damage() {
    let storage = Counted::new();
    let (_, served, _) = run_until_failure(&storage, &four_records());
    assert_eq!((storage.appends(), storage.syncs()), (4, 4));
    let files = storage.files.detached();
    let mut journal = files.journal().unwrap();
    let all = transactions(&journal);
    assert_eq!(all.len(), 4);

    // The third of four: records 3 and 4 are lost, and their numbers are
    // not given out again.
    let (offset, length, _) = all[2];
    journal[offset + length - 1] ^= 0x55;
    files.set_journal(Some(journal.clone()));
    let found = recovered(&files);
    assert_eq!(found.finding, Finding::Damaged(DamageCause::BodyChecksum));
    assert_eq!((found.total_record_count, found.skipped), (4, 2));

    let restarted = Counted::on(&files);
    let mut log = Log::open(&restarted).unwrap();
    assert!(log.damaged);
    assert_eq!(log.served.records, served.records[..2]);
    assert_eq!(log.served.total_record_count, 4);
    assert_eq!(restarted.files.damaged(), vec![(1, journal)]);
    log.change(&Op::Add(6, 0)).unwrap();
    let numbers: Vec<u64> = log
        .served
        .records
        .iter()
        .map(|record| record.sequence_number)
        .collect();
    assert_eq!(numbers, [1, 2, 5], "a reader sees the gap");
    // The image holds the gap, and a start reads it back.
    let again = Log::open(&Counted::on(&restarted.files.detached())).unwrap();
    assert_eq!(state(&again.served), state(&log.served));
    assert!(!again.damaged);
}

/// `torn_write_is_damage`: a last transaction whose header verifies and
/// whose body does not was begun and not finished. The log may have
/// answered for it: the start keeps the copy, moves past the record
/// number the torn body shows, and writes its image above the torn
/// transaction's number.
#[test]
fn a_torn_last_transaction_is_damage_and_neither_its_numbers_are_used_again() {
    let (files, served) = files_after(&four_records());
    let mut journal = files.journal().unwrap();
    let (offset, length, number) = *transactions(&journal).last().unwrap();
    journal[offset + length - 1] ^= 0x55;
    files.set_journal(Some(journal.clone()));
    let found = recovered(&files);
    assert_eq!(found.finding, Finding::Damaged(DamageCause::TornTail));
    assert_eq!((found.total_record_count, found.skipped), (4, 1));
    assert_eq!(found.last_number, number - 1);
    assert_eq!(found.highest_number, number, "the torn number is spent");

    let restarted = Counted::on(&files);
    let log = Log::open(&restarted).unwrap();
    assert!(log.damaged);
    assert_eq!(log.served.records, served.records[..3]);
    assert_eq!(log.served.total_record_count, 4);
    assert_eq!(restarted.files.damaged(), vec![(1, journal)]);
    assert!(
        restarted.numbers().iter().all(|written| *written > number),
        "{:?}",
        restarted.numbers()
    );
}

/// What is still cut: a tail too short to be a transaction, or a header
/// naming more octets than were written. No sync covered either, so
/// there is no copy and no damage, and the record number is free.
#[test]
fn a_tail_that_was_never_a_whole_transaction_is_cut_without_a_copy() {
    let (files, served) = files_after(&four_records());
    let whole = files.journal().unwrap();
    let (offset, length, _) = *transactions(&whole).last().unwrap();
    for keep in [5, journal::TRANSACTION_HEADER_LEN + 3, length - 1] {
        let files = files.detached();
        files.set_journal(Some(whole[..offset + keep].to_vec()));
        assert_eq!(recovered(&files).finding, Finding::Cut(offset), "{keep}");
        let restarted = Counted::on(&files);
        let mut log = Log::open(&restarted).unwrap();
        assert!(!log.damaged, "{keep}");
        assert_eq!(log.served.records, served.records[..3], "{keep}");
        assert_eq!(log.served.total_record_count, 3, "{keep}");
        assert_eq!(restarted.files.damaged().len(), 0, "{keep}");
        assert_eq!(restarted.files.journal().unwrap().len(), offset, "{keep}");
        log.change(&Op::Add(9, 0)).unwrap();
        assert_eq!(log.served.total_record_count, 4, "{keep}");
    }
}

/// `blank_journal_is_damage`: a journal with no header beside an image
/// is damage, with nothing to copy and nothing to read a number from.
/// Every record it held was numbered after the image, and it held no
/// more than its hard cap has room for, so the count moves past them
/// all: here the journal was filled to its cap with the shortest records
/// a log writes, and the start's count is at or past the last number
/// given out. The start after it finds a journal again and moves
/// nothing.
#[test]
fn a_blank_journal_beside_an_image_moves_the_count_past_all_it_could_have_held() {
    let storage = Counted::new();
    let mut log = Log::open(&storage).unwrap();
    let image = log.served.clone();
    let cap = log.journal.hard_cap();
    // Status records, a few thousand to a transaction, with no
    // checkpoint (the pass is pressed) until the next would not fit.
    let mut next = log.served.clone();
    loop {
        let mut building = log.pending.transaction();
        for _ in 0..4_000 {
            add(&mut next, status(LogStatus::LOG_DISABLED), &mut building);
        }
        let octets = building.end().unwrap();
        if storage.files.journal().unwrap().len() + octets > cap {
            break;
        }
        log.journal
            .pass(None, &log.pending, true, false, &|| true)
            .unwrap();
        log.pending.clear();
        log.served = next.clone();
    }
    assert_eq!(storage.images(), 1, "no checkpoint: all of it is journal");
    let given_out = log.served.total_record_count;
    assert!(given_out > 100_000, "{given_out}");
    let files = storage.files.detached();
    drop(log);

    for blank in [None, Some(Vec::new()), Some(vec![0xff; 64])] {
        let files = files.detached();
        files.set_journal(blank.clone());
        let found = recovered(&files);
        assert_eq!(found.finding, Finding::Damaged(DamageCause::Blank));
        let restarted = Counted::on(&files);
        let log = Log::open(&restarted).unwrap();
        assert!(log.damaged);
        // The image is the first one: every record was in the journal.
        assert_eq!(log.served.records, []);
        let count = log.served.total_record_count;
        assert!(count >= given_out, "{count} after {given_out}: {blank:?}");
        let most = (cap - TRANSACTIONS_OFFSET) as u64 / 13;
        assert_eq!(count, image.total_record_count + most);
        assert_eq!(found.skipped, most);
        let mut level = state(&log.served);
        level.total_record_count = image.total_record_count;
        assert_eq!(level, state(&image));
        let journal = restarted.files.journal().unwrap();
        assert_eq!(journal.len(), TRANSACTIONS_OFFSET, "{blank:?}");
        // Octets that are no journal (erased flash) are kept all the
        // same; no octets are nothing to keep.
        let octets = blank.as_ref().is_some_and(|blank| !blank.is_empty());
        assert_eq!(restarted.files.damaged().len(), usize::from(octets));
        // The next start finds the journal the first one wrote.
        drop(log);
        let again = Log::open(&Counted::on(&restarted.files.detached())).unwrap();
        assert!(!again.damaged);
        assert_eq!(again.served.total_record_count, count);
    }
}

/// `copy_failure_refuses`: a damaged journal whose copy cannot be kept
/// leaves the start unfinished, with nothing written and the storage
/// still open. Finished again once the copy can be kept, it goes on as
/// any damaged start does.
#[test]
fn a_copy_that_cannot_be_kept_hands_the_start_back_with_the_files_as_found() {
    let (files, served) = files_after(&four_records());
    let mut journal = files.journal().unwrap();
    let (offset, length, _) = transactions(&journal)[2];
    journal[offset + length - 1] ^= 0x55;
    files.set_journal(Some(journal.clone()));

    let storage = Counted::on(&files);
    let read = start::read::<AuditLogs>(oid(), storage.clone(), LockPolicy::Require).unwrap();
    assert!(read.damaged);
    let snapshot = read.snapshot.clone().expect("an image");
    storage.fail_next();
    let live = snapshot.clone();
    let Err(Unfinished::CopyOwed(starting, _)) = read.starting.finish(|| live) else {
        panic!("the start finished, or failed outright");
    };
    assert_eq!(storage.closes(), 0, "the lock is still held");
    assert_eq!((storage.images(), storage.empties()), (0, 0));
    assert_eq!(storage.files.damaged().len(), 0);
    assert_eq!(storage.files.journal(), Some(journal.clone()));
    assert_eq!(snapshot.records, served.records[..2]);

    // The same start again, nothing read anew: the copy is kept now.
    let started = starting.finish(|| snapshot).unwrap();
    assert_eq!(storage.files.damaged(), vec![(1, journal)]);
    assert!(
        started.written.is_some(),
        "the image in the journal's place"
    );
    assert_eq!(storage.closes(), 0);
    assert_eq!(recovered(&storage.files).finding, Finding::Sound);
}

/// A start handed back and then dropped closes its storage.
#[test]
fn a_start_handed_back_and_dropped_closes_its_storage() {
    let (files, _) = files_after(&four_records());
    let mut journal = files.journal().unwrap();
    let (offset, length, _) = transactions(&journal)[2];
    journal[offset + length - 1] ^= 0x55;
    files.set_journal(Some(journal));
    let storage = Counted::on(&files);
    let read = start::read::<AuditLogs>(oid(), storage.clone(), LockPolicy::Require).unwrap();
    storage.fail_next();
    let Err(unfinished) = read.starting.finish(configured) else {
        panic!("the start finished");
    };
    assert_eq!(storage.closes(), 0);
    drop(unfinished);
    assert_eq!(storage.closes(), 1);
}

/// `over_cap_journal_refuses`: a journal longer than a journal may be is
/// not set aside as damage. The start is refused and nothing changes.
#[test]
fn a_journal_past_its_limit_refuses_the_start() {
    let (files, _) = files_after(&four_records());
    let slots = [files.slot(0), files.slot(1)];
    let [first, second] = &slots;
    let most = AuditLogs::MAX_IMAGE_OCTETS;
    let refused = recover::<AuditLogs>(
        oid(),
        [
            SlotRead::of(first.as_deref(), most),
            SlotRead::of(second.as_deref(), most),
        ],
        None,
    );
    let error = refused.err().expect("a refusal");
    assert!(
        error
            .to_string()
            .contains("is longer than a journal may be"),
        "{error}"
    );
}

/// The journal's hard cap has the family's floor: an emptied journal has
/// room for the longest transaction, so a record as long as a record may
/// be goes into a new log, whose image is a few octets. A change longer
/// than one transaction is refused before it is queued.
#[test]
fn the_longest_record_fits_a_new_logs_journal_and_a_longer_change_is_not_queued() {
    let storage = Counted::new();
    let mut log = Log::open(&storage).unwrap();
    let long = journal::MAX_RECORD_LEN - 4096;
    log.change(&Op::Add(1, long)).unwrap();
    log.change(&Op::Add(2, long)).unwrap();
    let stored = Log::open(&Counted::on(&storage.files.detached())).unwrap();
    assert_eq!(state(&stored.served), state(&log.served));
    assert_eq!(stored.served.records.len(), 2);

    let mut pending = Pending::default();
    let mut building = pending.transaction();
    let mut next = log.served.clone();
    for id in 0..5 {
        add(&mut next, record(id, long), &mut building);
    }
    assert!(building.octets() > journal::MAX_TRANSACTION_LEN);
    assert_eq!(building.end(), Err(NotQueued::TooLong));
    assert!(pending.is_empty());
    assert_eq!(pending.octets(), 0);
    assert_eq!(pending.transaction().end(), Err(NotQueued::Empty));
}

/// Two requests' changes queued before one pass are two transactions,
/// each synchronized state the log answers for: the second of two long
/// ones is not joined to the first (together they pass a transaction's
/// limit, though the journal of a log this size has room for both), and
/// both are there after a restart.
#[test]
fn two_long_changes_queued_before_one_pass_are_two_transactions_and_both_stored() {
    let storage = Counted::new();
    let mut log = Log::open(&storage).unwrap();
    let long = journal::MAX_RECORD_LEN - 4096;
    // An image of four long records: a hard cap of twice that.
    for id in 1..=4 {
        log.change(&Op::Add(id, long)).unwrap();
    }
    log.resync().unwrap();
    assert!(log.journal.hard_cap() > 2 * 3 * long);
    let appends = storage.appends();
    let mut next = log.served.clone();
    for request in 0..2 {
        let mut building = log.pending.transaction();
        for id in 0..3 {
            make(&mut next, &Op::Add(10 * request + id, long), &mut building);
        }
        assert!(building.end().unwrap() > 3 * long);
    }
    log.journal
        .pass(None, &log.pending, true, false, &|| true)
        .unwrap();
    assert_eq!(storage.appends() - appends, 2);
    let stored = Log::open(&Counted::on(&storage.files.detached())).unwrap();
    assert!(!stored.damaged);
    assert_eq!(state(&stored.served), state(&next));
}

/// What 0.16 and earlier do with a slot: they read versions 1 to 4 and
/// refuse any other, without falling back to the other slot.
fn refused_by_0_16(slot: &[u8]) -> bool {
    let version = u16::from_be_bytes([slot[8], slot[9]]);
    !(1..=4).contains(&version)
}

/// An image 0.16 wrote has no journal. The first open writes it again as
/// version 5, one generation on, in the other slot, with a journal
/// behind it; 0.16 refuses that image, the newer of the two, so it never
/// falls back to its own. A second start finds nothing to do.
#[test]
fn an_image_of_0_16_is_written_again_as_version_5_which_0_16_refuses() {
    for description in [None, Some("plant room")] {
        let mut old = configured();
        old.generation = 7;
        let mut building = Pending::default();
        let mut entries = building.transaction();
        for id in 1..=3 {
            add(&mut old, record(id, 0), &mut entries);
        }
        drop(entries);
        old.description = description.map(String::from);
        let image = codec::encode(&old).unwrap();
        assert!(!refused_by_0_16(&image));
        // 0.16 wrote the slot its generation's parity names.
        let files = MemoryLogFiles::new();
        files.set_slot(1, Some(image.clone()));
        assert_eq!(recovered(&files).finding, Finding::Upgrade);

        let storage = Counted::on(&files);
        let log = Log::open(&storage).unwrap();
        assert!(!log.damaged);
        assert_eq!(state(&log.served), state(&old));
        let new = storage.files.slot(0).expect("the upgrade's image");
        assert!(refused_by_0_16(&new));
        assert_eq!(AuditLogs::written_version(&new), 5);
        assert_eq!(codec::decode(&new, oid()).unwrap().generation, 8);
        assert_eq!(storage.files.slot(1), Some(image));
        let journal = storage.files.journal().expect("a journal");
        assert_eq!(journal.len(), TRANSACTIONS_OFFSET);
        let found = recovered(&storage.files);
        assert_eq!((found.finding, found.slot), (Finding::Sound, Some(0)));
    }
}
