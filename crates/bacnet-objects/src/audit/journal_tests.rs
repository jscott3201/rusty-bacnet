//! The Audit Log on its journal, through the object (#2921 part 2, PR 5c):
//! a record is acknowledged once its sync has returned, and then is in
//! storage whatever a power cut or a failed call does next; no answer
//! waits for the checkpoint its change made due; a number is never given
//! out twice; a change no slot could hold is refused before it is queued;
//! 0.16's files open and are locked; and storage without locks is refused
//! unless the application allows it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use bacnet_types::bitstring::LogStatus;
use bacnet_types::constructed::{
    BACnetAuditLogDatum, BACnetAuditLogRecord, BACnetAuditNotification, BACnetRecipient,
};
use bacnet_types::enums::{AuditOperation, ErrorClass, ObjectType, PropertyIdentifier};
use bacnet_types::error::{Error, RemoteError};
use bacnet_types::primitives::{BACnetTimeStamp, Date, ObjectIdentifier, PropertyValue, Time};

use super::test_support::{storage, stored};
use super::{
    AuditLogNotificationSink, AuditLogObject, AuditLogSnapshot, CompletedAuditReceipt,
    ConfirmedAuditNotificationOutcome,
};
use crate::clock::{ClockFrame, ClockReader};
use crate::log_persistence::storage::without_os_locks;
use crate::log_persistence::tests::Counted;
use crate::log_persistence::{
    LockPolicy, LogLimits, LogOpened, LogPart, LogStorage, MemoryLogFiles,
};
use crate::snapshot::journal::{MARK_LEN, TRANSACTIONS_OFFSET};
use crate::traits::{BACnetObject, Timed};

pub(super) const INSTANCE: u32 = 1;

fn oid() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::AUDIT_LOG, INSTANCE).unwrap()
}

fn date() -> Date {
    Date {
        year: 126,
        month: 12,
        day: 12,
        day_of_week: 6,
    }
}

fn time(second: u8) -> Time {
    Time {
        hour: 12,
        minute: 0,
        second,
        hundredths: 0,
    }
}

struct FixedClock;

impl ClockReader for FixedClock {
    fn read_clock(&self) -> Option<ClockFrame> {
        Some(ClockFrame {
            local_date: date(),
            local_time: time(30),
            utc_offset: 0,
            daylight_savings_status: false,
        })
    }
}

pub(super) fn clocked(mut log: AuditLogObject) -> AuditLogObject {
    log.bind_clocks(&crate::traits::Clocks {
        clock: Some(Arc::new(FixedClock)),
        ..crate::traits::Clocks::default()
    });
    log
}

/// A notification `id` tells apart, its comment `padding` octets long. A
/// second one sent the same, as a forwarder sends it again, merges into
/// the record the first made and changes nothing.
pub(super) fn notification(id: u8, padding: usize) -> BACnetAuditNotification {
    let device = |instance| {
        BACnetRecipient::Device(ObjectIdentifier::new(ObjectType::DEVICE, instance).unwrap())
    };
    BACnetAuditNotification {
        source_timestamp: Some(BACnetTimeStamp::Time(time(0))),
        target_timestamp: Some(BACnetTimeStamp::Time(time(0))),
        source_device: device(1),
        source_object: None,
        operation: AuditOperation::WRITE,
        source_comment: Some("x".repeat(padding)),
        target_comment: None,
        invoke_id: Some(id),
        source_user_id: None,
        source_user_role: None,
        target_device: device(2),
        target_object: None,
        target_property: None,
        target_priority: None,
        target_value: None,
        current_value: None,
        result: None,
    }
}

pub(super) fn record(id: u8, padding: usize) -> BACnetAuditLogRecord {
    BACnetAuditLogRecord {
        timestamp: (date(), time(1)),
        datum: BACnetAuditLogDatum::AuditNotification(notification(id, padding)),
    }
}

/// What a log serves, as a snapshot whose generation, storage's own, is
/// set aside.
pub(super) fn served(log: &AuditLogObject) -> AuditLogSnapshot {
    AuditLogSnapshot {
        generation: 0,
        ..log.current_snapshot()
    }
}

/// What a start would serve from `files`, its generation set aside.
fn stored_in(files: &MemoryLogFiles) -> AuditLogSnapshot {
    AuditLogSnapshot {
        generation: 0,
        ..stored(files, oid()).unwrap().unwrap()
    }
}

pub(super) fn numbers(log: &AuditLogObject) -> Vec<u64> {
    log.records()
        .iter()
        .map(|record| record.sequence_number)
        .collect()
}

/// Storage that counts and fails as [`Counted`] does, whose images can
/// also be failed, or held at their start, on request: a checkpoint and
/// an image from memory both begin one.
pub(super) struct Images {
    pub(super) inner: Arc<Counted>,
    /// Fail the start of every image while set.
    pub(super) fail: AtomicBool,
    /// Images failed so far.
    pub(super) failed: AtomicUsize,
    /// Fail every copy of a damaged journal while set.
    pub(super) fail_copies: AtomicBool,
    /// Copies of a damaged journal tried so far.
    pub(super) copies: AtomicUsize,
    /// The next image's start, or copy of a damaged journal, reports on
    /// the first and waits for the second.
    hold: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
}

impl Images {
    pub(super) fn on(files: &MemoryLogFiles) -> Arc<Self> {
        Arc::new(Self {
            inner: Counted::on(files),
            fail: AtomicBool::new(false),
            failed: AtomicUsize::new(0),
            fail_copies: AtomicBool::new(false),
            copies: AtomicUsize::new(0),
            hold: Mutex::new(None),
        })
    }

    pub(super) fn hold(&self) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (reached, reached_rx) = mpsc::channel();
        let (go, go_rx) = mpsc::channel();
        *self.hold.lock().unwrap() = Some((reached, go_rx));
        (reached_rx, go)
    }
}

impl LogStorage for Images {
    fn open(
        &self,
        blank_journal: &[u8; TRANSACTIONS_OFFSET],
        limits: LogLimits,
    ) -> Result<LogOpened, Error> {
        self.inner.open(blank_journal, limits)
    }

    fn read(&self, part: LogPart, offset: usize, buffer: &mut [u8]) -> Result<usize, Error> {
        self.inner.read(part, offset, buffer)
    }

    fn append(&self, transactions: &[u8]) -> Result<(), Error> {
        self.inner.append(transactions)
    }

    fn sync(&self) -> Result<(), Error> {
        self.inner.sync()
    }

    fn cut_journal(&self, len: usize) -> Result<(), Error> {
        self.inner.cut_journal(len)
    }

    fn begin_image(&self, spare: usize) -> Result<(), Error> {
        let hold = self.hold.lock().unwrap().take();
        if let Some((reached, go)) = hold {
            let _ = reached.send(());
            let _ = go.recv();
        }
        if self.fail.load(Ordering::SeqCst) {
            self.failed.fetch_add(1, Ordering::SeqCst);
            return Err(crate::snapshot::backend_failed("injected image failure").into());
        }
        self.inner.begin_image(spare)
    }

    fn write_image(&self, chunk: &[u8]) -> Result<(), Error> {
        self.inner.write_image(chunk)
    }

    fn finish_image(&self) -> Result<(), Error> {
        self.inner.finish_image()
    }

    fn abandon_image(&self) -> Result<(), Error> {
        self.inner.abandon_image()
    }

    fn empty_journal(&self, mark: &[u8; MARK_LEN]) -> Result<(), Error> {
        self.inner.empty_journal(mark)
    }

    fn keep_damaged(&self, most: usize) -> Result<(), Error> {
        self.copies.fetch_add(1, Ordering::SeqCst);
        // A start owed its copy tries it before any image.
        let hold = self.hold.lock().unwrap().take();
        if let Some((reached, go)) = hold {
            let _ = reached.send(());
            let _ = go.recv();
        }
        if self.fail_copies.load(Ordering::SeqCst) {
            return Err(crate::snapshot::backend_failed("injected copy failure").into());
        }
        self.inner.keep_damaged(most)
    }

    fn close(&self) {
        self.inner.close();
    }
}

/// The journal's octets as they stand.
fn journal_len(files: &MemoryLogFiles) -> usize {
    files.journal().map_or(0, |journal| journal.len())
}

/// Add records of one length until the next one makes a checkpoint due;
/// returns the next record's id.
pub(super) fn fill_to_a_checkpoint(log: &mut AuditLogObject, files: &MemoryLogFiles) -> u8 {
    let checkpoint = crate::log_persistence::store::MIN_CHECKPOINT_OCTETS;
    let mut id = 0;
    loop {
        let before = journal_len(files);
        id += 1;
        log.add_record(record(id, 1_000)).unwrap();
        log.wait_for_commits();
        let after = journal_len(files);
        if after > before && after + (after - before) >= checkpoint {
            return id + 1;
        }
    }
}

/// Condition 1 (§18.9): a change is acknowledged once its sync returns.
/// The checkpoint its change made due runs after that and fails here: the
/// change is stored, served and answered as stored, so a forwarder that
/// sends it again finds it held and stores nothing, and spends no number.
/// The change after it goes behind an image from memory and fails with
/// it, spending its number once; one refused while storage refuses spends
/// none; and once the pass's image lands the next number follows on.
/// Every acknowledged record is there after a restart.
#[test]
fn a_change_whose_checkpoint_fails_after_its_sync_is_stored_and_no_number_is_spent_twice() {
    let files = MemoryLogFiles::new();
    let images = Images::on(&files);
    let mut log = clocked(
        AuditLogObject::new(INSTANCE, "AL-1", 200, images.clone(), LockPolicy::Require).unwrap(),
    );
    images.fail.store(true, Ordering::SeqCst);
    let mut id = 0u8;
    let last = loop {
        id += 1;
        let receipt = CompletedAuditReceipt::new(vec![id], 1_000).unwrap();
        assert_eq!(
            log.store_confirmed_notifications_with_change(
                &[notification(id, 1_000)],
                2_000,
                receipt,
            )
            .unwrap(),
            (ConfirmedAuditNotificationOutcome::Stored, true),
        );
        log.wait_for_commits();
        if images.failed.load(Ordering::SeqCst) > 0 {
            break log.total_record_count();
        }
        assert!(id < 120, "a checkpoint came due");
    };
    assert_eq!(last, u64::from(id));
    assert_eq!(numbers(&log), (1..=last).collect::<Vec<_>>());
    assert_eq!(stored_in(&files), served(&log));

    // Sent again, confirmed and not: held already.
    let syncs = images.inner.syncs();
    let again = CompletedAuditReceipt::new(vec![id], 1_000).unwrap();
    assert_eq!(
        log.store_confirmed_notifications_with_change(&[notification(id, 1_000)], 2_000, again)
            .unwrap(),
        (ConfirmedAuditNotificationOutcome::Duplicate, false),
    );
    assert!(
        !log.store_notifications_with_change(&[notification(id, 1_000)], 2_000)
            .unwrap()
    );
    assert_eq!(
        (log.total_record_count(), images.inner.syncs()),
        (last, syncs)
    );

    // Behind an image from memory that fails: the number is spent.
    assert!(
        log.store_notifications_with_change(&[notification(id + 1, 0)], 2_000)
            .is_err()
    );
    assert_eq!(log.total_record_count(), last + 1);
    // Refused while storage refuses: nothing is spent.
    images.fail.store(false, Ordering::SeqCst);
    assert!(
        log.store_notifications_with_change(&[notification(id + 2, 0)], 2_000)
            .is_err()
    );
    assert_eq!(log.total_record_count(), last + 1);
    // The pass starts the wait, and writes the image once it has run.
    log.advance_monotonic_time(Duration::from_secs(10));
    log.advance_monotonic_time(Duration::from_secs(11));
    log.wait_for_commits();
    assert!(
        log.store_notifications_with_change(&[notification(id + 3, 0)], 2_000)
            .unwrap()
    );
    assert_eq!(log.records().back().unwrap().sequence_number, last + 2);
    let before = served(&log);
    drop(log);
    let restarted =
        AuditLogObject::new(INSTANCE, "AL-1", 200, storage(&files), LockPolicy::Require).unwrap();
    assert_eq!(served(&restarted), before);
}

/// Condition 2 (§18.9): the answer comes after the sync; the checkpoint
/// the change made due follows it. With the checkpoint held at its
/// image's start, the change is answered all the same.
#[test]
fn no_answer_waits_for_the_checkpoint_its_change_made_due() {
    let files = MemoryLogFiles::new();
    let images = Images::on(&files);
    let mut log =
        AuditLogObject::new(INSTANCE, "AL-1", 200, images.clone(), LockPolicy::Require).unwrap();
    let id = fill_to_a_checkpoint(&mut log, &files);
    let empties = images.inner.empties();
    let (reached, go) = images.hold();
    let (answer, answered) = mpsc::channel();
    let adding = std::thread::spawn(move || {
        let _ = answer.send(log.add_record(record(id, 1_000)));
        log
    });
    let answered = answered.recv_timeout(Duration::from_secs(10));
    let held = reached.recv_timeout(Duration::from_secs(10));
    let _ = go.send(());
    let log = adding.join().unwrap();
    assert!(
        matches!(answered, Ok(Ok(Some(_)))),
        "the answer waited for the checkpoint: {answered:?}"
    );
    assert!(held.is_ok(), "the checkpoint was due");
    log.wait_for_commits();
    assert_eq!(images.inner.empties(), empties + 1);
    assert_eq!(stored_in(&files), served(&log));
}

/// Condition 6 (§18.9): a change that would leave the log longer than a
/// slot holds is refused before it is queued, by the measure a replay of
/// the journal takes, so no start meets it as damage. Nothing is stored
/// and no number is spent; a change that fits still goes through.
#[test]
fn a_change_no_slot_could_hold_is_refused_before_it_is_queued() {
    let files = MemoryLogFiles::new();
    let counted = Counted::on(&files);
    let mut log =
        AuditLogObject::new(INSTANCE, "AL-1", 8, counted.clone(), LockPolicy::Require).unwrap();
    log.add_record(record(1, 0)).unwrap();
    let before = served(&log);
    let appends = counted.appends();
    use crate::log_persistence::store::family::ImageFamily;
    let most = crate::log_persistence::store::audit::AuditLogs::MAX_IMAGE_OCTETS;
    // The log as if it were 100 octets short of a slot's length.
    let left = 100;
    log.store.set_image_octets(most - left);
    let error = log.add_record(record(2, 200)).unwrap_err();
    assert!(error.to_string().contains("slot"), "{error}");
    assert_eq!(served(&log), before);
    assert_eq!(counted.appends(), appends);
    // A record that fits the octets left is taken, numbered on by one.
    let status = BACnetAuditLogRecord {
        timestamp: (date(), time(2)),
        datum: BACnetAuditLogDatum::LogStatus(LogStatus::empty()),
    };
    assert_eq!(log.add_record(status).unwrap(), Some(2));
    assert!(log.store.image_octets() <= most);
    assert_eq!(stored_in(&files), served(&log));
}

// ---------------------------------------------------------------------------
// Power cuts and failed calls at every step
// ---------------------------------------------------------------------------

/// One change to the log through the object: in place, or staged as the
/// server stages it, its job awaited before the request finishes it.
#[derive(Clone, Copy, Debug)]
enum Op {
    Add(u8, usize),
    Confirmed(u8),
    Unconfirmed(u8),
    Enable(bool),
    Resize(u64),
    Describe(&'static str),
    Purge,
    StagedBatch(u8),
    StagedEnable(bool),
}

fn script() -> Vec<Op> {
    let mut ops = vec![
        Op::Add(1, 0),
        Op::Confirmed(2),
        Op::Unconfirmed(3),
        Op::Describe("first floor"),
        Op::Enable(false),
        Op::Resize(3),
        Op::Resize(8),
        Op::Enable(true),
        Op::Purge,
    ];
    // Enough to make a checkpoint due, and more after it, staged changes
    // among them.
    ops.extend((10..20).map(|id| Op::Add(id, 4_096)));
    ops.push(Op::StagedBatch(35));
    ops.extend((20..30).map(|id| Op::Add(id, 4_096)));
    ops.extend([
        Op::Confirmed(40),
        Op::StagedEnable(false),
        Op::StagedEnable(true),
        Op::StagedBatch(42),
        Op::Add(41, 0),
    ]);
    ops
}

/// The server's pass, each a hundred seconds after the one before on this
/// thread: any image from memory a failure is owed is due at it.
fn pass(log: &mut AuditLogObject) {
    thread_local!(static NOW: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });
    let now = NOW.with(|now| {
        now.set(now.get() + 100);
        now.get()
    });
    log.advance_monotonic_time(Duration::from_secs(now));
}

fn make(log: &mut AuditLogObject, op: Op) -> Result<(), Error> {
    let write = |log: &mut AuditLogObject, property, value| {
        log.write_property(property, None, value, None).map(drop)
    };
    match op {
        Op::Add(id, padding) => log.add_record(record(id, padding)).map(drop),
        Op::Confirmed(id) => {
            let receipt = CompletedAuditReceipt::new(vec![id], 1_000).unwrap();
            log.store_confirmed_notifications(&[notification(id, 0)], 2_000, receipt)
                .map(drop)
        }
        Op::Unconfirmed(id) => log.store_notifications(&[notification(id, 0)], 2_000),
        Op::Enable(on) => write(log, PropertyIdentifier::ENABLE, PropertyValue::Boolean(on)),
        Op::Resize(size) => write(
            log,
            PropertyIdentifier::BUFFER_SIZE,
            PropertyValue::Unsigned(size),
        ),
        Op::Describe(text) => write(
            log,
            PropertyIdentifier::DESCRIPTION,
            PropertyValue::CharacterString(text.into()),
        ),
        Op::Purge => log.purge().map(drop),
        Op::StagedBatch(id) => loop {
            match log.stage_notification_batch(&[notification(id, 0)], 2_000, None)? {
                super::AuditBatchStage::Staged(batch) => {
                    let held = log.held_notifications();
                    super::staging_tests::block_on(batch.saved());
                    // The server's pass may come before the request is back.
                    pass(log);
                    log.finish_notification_batch(batch)?;
                    // A batch whose job failed is held (#3088): not
                    // stored, so not acknowledged; a failed call.
                    if log.held_notifications() > held {
                        return Err(Error::protocol(
                            ErrorClass::DEVICE,
                            bacnet_types::enums::ErrorCode::OPERATIONAL_PROBLEM,
                        ));
                    }
                    break Ok(());
                }
                super::AuditBatchStage::Done(..) => break Ok(()),
                // What was held is staged first.
                super::AuditBatchStage::Busy(wait) => super::staging_tests::block_on(wait),
                // Held in memory while the log refuses records: not
                // stored, so not acknowledged; refused as a service.
                super::AuditBatchStage::Held => {
                    break Err(Error::protocol(
                        ErrorClass::SERVICES,
                        bacnet_types::enums::ErrorCode::OPERATIONAL_PROBLEM,
                    ));
                }
            }
        },
        Op::StagedEnable(on) => {
            use crate::durable::{DurableWrites, PendingWrite, StageStep};
            let value = PropertyValue::Boolean(on);
            let staged = log.stage_writes(&[PendingWrite {
                property: PropertyIdentifier::ENABLE,
                array_index: None,
                value: value.clone(),
            }]);
            let wait = match staged {
                StageStep::Staged(wait) => Some(wait),
                _ => None,
            };
            if let Some(wait) = &wait {
                super::staging_tests::block_on(wait.clone());
                log.wait_for_commits();
                pass(log);
            }
            let made = write(log, PropertyIdentifier::ENABLE, value);
            if let Some(wait) = &wait {
                log.release_staged_write(wait);
            }
            made
        }
    }
}

fn opened(storage: Arc<dyn LogStorage>) -> Result<AuditLogObject, Error> {
    AuditLogObject::new(INSTANCE, "AL-1", 8, storage, LockPolicy::Require).map(clocked)
}

/// `got` is `want`, Total_Record_Count the same or further on: a start
/// that finds damage counts past every number it may have given out.
fn is_at_or_past(got: &AuditLogSnapshot, want: &AuditLogSnapshot) -> bool {
    let level = AuditLogSnapshot {
        total_record_count: want.total_record_count,
        ..got.clone()
    };
    &level == want && got.total_record_count >= want.total_record_count
}

/// The state after each change of the script with nothing failing, the
/// first the log as configured; and the steps it took.
fn reference() -> (Vec<AuditLogSnapshot>, usize) {
    let counted = Counted::new();
    let mut log = opened(counted.clone()).unwrap();
    let start = counted.faults().steps();
    let mut states = vec![served(&log)];
    for op in script() {
        make(&mut log, op).unwrap();
        log.wait_for_commits();
        states.push(served(&log));
    }
    (states, counted.faults().steps() - start)
}

/// A power cut before each step the script takes, in every state the cut
/// may leave the files: a restart serves every change acknowledged before
/// the cut, and the change in flight whole or not at all, and never one
/// that was not tried; and its next record is numbered after all it
/// serves.
#[test]
fn every_acknowledged_change_survives_a_power_cut_before_any_step() {
    let (states, steps) = reference();
    for step in 0..steps + 2 {
        let counted = Counted::new();
        let mut log = opened(counted.clone()).unwrap();
        // Counted from the log's open, which has taken its own steps.
        counted.faults().crash_at(counted.faults().steps() + step);
        let mut done = 0;
        for op in script() {
            let outcome = make(&mut log, op);
            log.wait_for_commits();
            if outcome.is_err() {
                break;
            }
            done += 1;
        }
        let acknowledged = &states[done];
        let in_flight = states.get(done + 1);
        let cuts = counted.faults().crash_states();
        drop(log);
        for (index, cut) in cuts.iter().enumerate() {
            let what = format!("cut before step {step}, state {index}");
            let mut restarted = opened(storage(&cut.files)).expect(&what);
            let got = served(&restarted);
            assert!(
                is_at_or_past(&got, acknowledged)
                    || in_flight.is_some_and(|tried| is_at_or_past(&got, tried)),
                "{what}: {got:?}"
            );
            if got.log_enable {
                let next = restarted.add_record(record(99, 0)).expect(&what);
                assert_eq!(next, Some(got.total_record_count + 1), "{what}");
            }
        }
    }
}

/// A call that fails at each step the script takes, once: each change
/// whose call came back is in storage, the failed one is not served, and
/// the numbers it took are spent: no later record takes one, and a
/// restart serves what the log served.
#[test]
fn a_failed_call_at_any_step_leaves_storage_as_the_log_serves_it() {
    let (_, steps) = reference();
    for step in 0..steps + 2 {
        let counted = Counted::new();
        let mut log = opened(counted.clone()).unwrap();
        counted.faults().fail_at(counted.faults().steps() + step);
        // The numbers of failed changes.
        let mut spent: Vec<u64> = Vec::new();
        let mut failures = 0;
        for op in script() {
            let before = log.total_record_count();
            let outcome = make(&mut log, op);
            log.wait_for_commits();
            match outcome {
                // A change the script makes after the failed one may not
                // apply to the log as it stands, disabled where the
                // script expected it enabled: refused, as any write.
                Err(Error::Remote(RemoteError::Error { class, .. }))
                    if class == ErrorClass::PROPERTY || class == ErrorClass::SERVICES => {}
                Err(_) => {
                    failures += 1;
                    spent.extend(before + 1..=log.total_record_count());
                }
                Ok(()) => {}
            }
        }
        // One step fails once: one call at most.
        assert!(failures <= 1, "step {step}: {failures} failures");
        let ended = served(&log);
        let held = numbers(&log);
        assert!(
            held.windows(2).all(|pair| pair[0] < pair[1]),
            "step {step}: {held:?}"
        );
        assert!(
            held.iter().all(|number| !spent.contains(number)),
            "step {step}: {spent:?} taken again in {held:?}"
        );
        drop(log);
        let restarted = opened(storage(&counted.files)).unwrap();
        assert_eq!(served(&restarted), ended, "step {step}");
    }
}

// ---------------------------------------------------------------------------
// Files: 0.16's layout, the lock, storage without locks
// ---------------------------------------------------------------------------

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A base path in a directory of its own, removed on drop.
pub(super) struct TempBase(PathBuf);

impl TempBase {
    pub(super) fn new(label: &str) -> Self {
        let serial = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rusty-bacnet-audit-journal-{label}-{}-{serial}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir.join("audit-1"))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }

    fn beside(&self, suffix: &str) -> PathBuf {
        let mut path = self.0.clone().into_os_string();
        path.push(suffix);
        PathBuf::from(path)
    }
}

impl Drop for TempBase {
    fn drop(&mut self) {
        if let Some(parent) = self.0.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }
}

/// The text of a log refused for its storage's configuration.
pub(super) fn refusal(opened: Result<AuditLogObject, Error>) -> String {
    match opened {
        Err(Error::InvalidConfig(refusal)) => refusal.to_string(),
        Err(other) => panic!("expected a refusal, got {other:?}"),
        Ok(_) => panic!("expected a refusal, and the log opened"),
    }
}

/// Whether 0.16 would refuse a slot: it read versions 1 to 4, and refused
/// any other without falling back to the older slot.
fn refused_by_0_16(slot: &[u8]) -> bool {
    !(1..=4).contains(&u16::from_be_bytes([slot[8], slot[9]]))
}

/// Condition 4 (§18.9): the files `FileAuditLogPersistence` kept in 0.16,
/// an image in the slot its generation's parity named and nothing else,
/// open through the object: it serves their state, writes it again as a
/// version 5 image that 0.16 refuses in the other slot, and starts a
/// journal. The lock file 0.16 did not have is taken: a second log on the
/// same files is refused while the first has them, and opens once it has
/// let go; records stored since are there.
#[test]
fn files_0_16_kept_open_through_the_object_and_are_locked_from_then_on() {
    let base = TempBase::new("upgrade");
    let mut old = AuditLogSnapshot {
        object_identifier: oid(),
        generation: 7,
        capacity: 4,
        log_enable: true,
        total_record_count: 3,
        records: Vec::new(),
        completed_receipts: vec![CompletedAuditReceipt::new(vec![9], 1_000).unwrap()],
        description: Some("plant room".into()),
    };
    for number in 2..=3 {
        old.records
            .push(bacnet_types::constructed::BACnetAuditLogRecordResult {
                sequence_number: number,
                record: record(number as u8, 0),
            });
    }
    let image = crate::snapshot::audit_log::encode(&old).unwrap();
    assert!(!refused_by_0_16(&image));
    std::fs::write(base.beside(".slot1"), &image).unwrap();

    let mut log =
        AuditLogObject::with_file(INSTANCE, "AL-1", 4, base.path(), LockPolicy::Require).unwrap();
    assert_eq!(
        served(&log),
        AuditLogSnapshot {
            generation: 0,
            ..old.clone()
        }
    );
    let upgraded = std::fs::read(base.beside(".slot0")).unwrap();
    assert!(refused_by_0_16(&upgraded));
    assert_eq!(std::fs::read(base.beside(".slot1")).unwrap(), image);
    assert!(base.beside(".journal").exists());
    assert!(base.beside(".lock").exists());

    let second = AuditLogObject::with_file(INSTANCE, "AL-1", 4, base.path(), LockPolicy::Require);
    assert!(refusal(second).contains("already open"));

    assert_eq!(log.add_record(record(4, 0)).unwrap(), Some(4));
    let before = served(&log);
    drop(log);
    let reopened =
        AuditLogObject::with_file(INSTANCE, "AL-1", 4, base.path(), LockPolicy::Require).unwrap();
    assert_eq!(served(&reopened), before);
}

/// The lock opt-in (maintainer decision 2026-12-11): on a file system
/// that has no locks the log refuses to open, having made nothing,
/// unless the application allows unlocked storage; where there are
/// locks, requiring one changes nothing.
#[test]
fn storage_without_locks_opens_only_when_the_application_allows_it() {
    let base = TempBase::new("unlocked");
    let refused = without_os_locks(|| {
        AuditLogObject::with_file(INSTANCE, "AL-1", 4, base.path(), LockPolicy::Require)
    });
    assert!(refusal(refused).contains("requires a file lock"));
    assert!(!base.beside(".journal").exists());
    assert!(!base.beside(".slot0").exists());

    let mut allowed = without_os_locks(|| {
        AuditLogObject::with_file(
            INSTANCE,
            "AL-1",
            4,
            base.path(),
            LockPolicy::WarnIfUnsupported,
        )
    })
    .unwrap();
    assert_eq!(allowed.add_record(record(1, 0)).unwrap(), Some(1));
    drop(allowed);
    let locked =
        AuditLogObject::with_file(INSTANCE, "AL-1", 4, base.path(), LockPolicy::Require).unwrap();
    assert_eq!(numbers(&locked), [1]);
}

/// Stop and release (§16, PR 4 and 5a): a log told to let go of its
/// storage holds its lock no more, and once the release is finished the
/// storage is closed and free: a new log opens the same files with the
/// old one still alive, and finds every record. A release after a failure
/// whose image from memory did not land says so, and frees the storage
/// all the same. The old log stores nothing more: it refuses records
/// rather than take one it keeps nowhere.
#[test]
fn a_log_that_lets_go_of_its_storage_leaves_it_whole_and_free() {
    use crate::durable::DurableWrites;
    for failing in [false, true] {
        let files = MemoryLogFiles::new();
        let images = Images::on(&files);
        let mut first =
            AuditLogObject::new(INSTANCE, "AL-1", 8, images.clone(), LockPolicy::Require).unwrap();
        first.add_record(record(1, 0)).unwrap();
        if failing {
            // The append fails, and the image that answers it too.
            images.fail.store(true, Ordering::SeqCst);
            images.inner.fail_next();
            assert!(first.add_record(record(2, 0)).is_err());
            first.wait_for_commits();
        }
        assert!(first.holds_storage_lock());
        assert!(
            AuditLogObject::new(INSTANCE, "AL-1", 8, storage(&files), LockPolicy::Require).is_err()
        );

        let release = first.release_storage().expect("a release");
        assert!(!first.holds_storage_lock());
        assert!(first.release_storage().is_none(), "once");
        assert_eq!(release.finish().is_err(), failing);
        assert_eq!(images.inner.closes(), 1);
        let second = AuditLogObject::new(INSTANCE, "AL-1", 8, storage(&files), LockPolicy::Require)
            .expect("the storage is free");
        assert_eq!(numbers(&second), [1]);

        assert!(first.add_record(record(3, 0)).is_err());
        assert_eq!(numbers(&first), [1]);
        drop(first);
        drop(second);
        let after =
            AuditLogObject::new(INSTANCE, "AL-1", 8, storage(&files), LockPolicy::Require).unwrap();
        assert_eq!(numbers(&after), [1]);
    }
}
