//! Durable logs for the `log_persistence` suite, its octets test and the
//! `stress-test logs` scenario (#2921): a storage that counts what each log
//! hands it, the four durable log kinds filled to a given size, and the
//! records they take.
//!
//! The count is taken at the storage boundary: the octets a log hands its
//! storage, not what a backend lays out on disk.
//!
//! Every durable log, the Audit Log included since #2921 part 2, keeps an
//! image and a journal ([`LogStorage`]). The storage here passes every
//! call to the stack's memory or file storage and counts the octets of
//! each journal append, each part of an image and each journal mark, the
//! calls that end with a synchronization (a journal sync, an image
//! finished, a journal emptied), and the time each call took. An Audit
//! Log waits for the sync of each change before it takes it, so its
//! counts are whole when the call that made the change returns.
#![allow(clippy::print_stderr)] // a failed commit is reported on the console

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use bacnet_objects::audit::{AuditLogObject, AuditLogSnapshot};
use bacnet_objects::clock::{ClockFrame, ClockReader};
use bacnet_objects::durable::DurableWrites;
use bacnet_objects::event_log::EventLogObject;
use bacnet_objects::log_persistence::{
    FileLogStorage, LockPolicy, LogCommitCadence, LogLimits, LogOpened, LogPart, LogStorage,
    MemoryLogFiles, MemoryLogStorage,
};
use bacnet_objects::snapshot::audit_log;
use bacnet_objects::snapshot::journal::{MARK_LEN, TRANSACTIONS_OFFSET, new_journal};
use bacnet_objects::traits::{Clocks, Timed};
use bacnet_objects::trend::{TrendLogMultipleObject, TrendLogObject};
use bacnet_types::constructed::{
    AuditPropertyReference, BACnetAuditLogDatum, BACnetAuditLogRecord, BACnetAuditLogRecordResult,
    BACnetAuditNotification, BACnetEventLogRecord, BACnetLogMultipleRecord, BACnetLogRecord,
    BACnetRecipient, EventLogDatum, EventNotificationRequest, LogData, LogDatum, LogValue,
    NotificationParameters,
};
use bacnet_types::enums::{
    AuditOperation, EventState, EventType, NotifyType, ObjectType, PropertyIdentifier,
};
use bacnet_types::error::Error;
use bacnet_types::primitives::{BACnetTimeStamp, Date, ObjectIdentifier, StatusFlags, Time};
use bacnet_types::sync::{CondvarExt, MutexExt};

/// What a [`CountingStorage`] has taken so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Storage calls that succeeded and that a file backend ends with a
    /// synchronization: one per journal sync, image finished or journal
    /// emptied.
    pub syncs: u64,
    /// Images written whole and synchronized: a log's first image, each
    /// checkpoint and each image written from memory.
    pub images: u64,
    /// Octets handed to storage (see the module comment).
    pub octets: u64,
    /// Time the storage spent in its calls, on the writer thread.
    pub commit_time: Duration,
    /// The longest of them (see [`since`](Self::since)).
    pub longest_commit: Duration,
    /// Storage calls that failed.
    pub failures: u64,
}

impl Counts {
    /// What was taken between `earlier` and this; the longest commit is
    /// this one's, since the storage started or last
    /// [cleared it](CountingStorage::clear_longest).
    pub fn since(&self, earlier: &Counts) -> Counts {
        Counts {
            syncs: self.syncs - earlier.syncs,
            images: self.images - earlier.images,
            octets: self.octets - earlier.octets,
            commit_time: self.commit_time - earlier.commit_time,
            longest_commit: self.longest_commit,
            failures: self.failures - earlier.failures,
        }
    }
}

/// What a log with a journal has handed a [`CountingStorage`], by kind:
/// the parts of [`Counts::octets`], which a test can gate one by one.
/// How many records one transaction carries depends on how the writer
/// thread is scheduled against the caller; these figures let a test take
/// that out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JournalCounts {
    /// Journal appends that succeeded: one per transaction, a sync
    /// marker included.
    pub transactions: u64,
    /// Their octets.
    pub transaction_octets: u64,
    /// Journal syncs that succeeded; the log follows each with a marker.
    pub journal_syncs: u64,
    /// Octets of image parts written.
    pub image_octets: u64,
    /// Times the journal was emptied, each with a mark.
    pub empties: u64,
}

impl JournalCounts {
    /// What was taken between `earlier` and this.
    pub fn since(&self, earlier: &JournalCounts) -> JournalCounts {
        JournalCounts {
            transactions: self.transactions - earlier.transactions,
            transaction_octets: self.transaction_octets - earlier.transaction_octets,
            journal_syncs: self.journal_syncs - earlier.journal_syncs,
            image_octets: self.image_octets - earlier.image_octets,
            empties: self.empties - earlier.empties,
        }
    }
}

/// One log's storage, counting what it is handed. See the module comment.
pub struct CountingStorage {
    /// Where a [seed](Self::seed_audit) goes: the memory files, or the
    /// base path.
    seed: Seed,
    /// The storage a log is kept in: the stack's, in memory or in files at
    /// the base path.
    log: Box<dyn LogStorage>,
    counts: Mutex<Counts>,
    journal: Mutex<JournalCounts>,
    landed: Condvar,
}

impl CountingStorage {
    /// Storage in memory.
    pub fn memory() -> Arc<Self> {
        let files = MemoryLogFiles::new();
        let log = Box::new(MemoryLogStorage::new(files.clone()));
        Self::with(Seed::Memory(files), log)
    }

    /// The stack's file storage at `base`, for its wall time.
    pub fn file(base: &Path) -> Arc<Self> {
        let log = FileLogStorage::new(base, LockPolicy::WarnIfUnsupported).expect("a base path");
        Self::with(Seed::File(base.to_path_buf()), Box::new(log))
    }

    fn with(seed: Seed, log: Box<dyn LogStorage>) -> Arc<Self> {
        Arc::new(Self {
            seed,
            log,
            counts: Mutex::new(Counts::default()),
            journal: Mutex::new(JournalCounts::default()),
            landed: Condvar::new(),
        })
    }

    /// Hand an Audit Log opened on this storage `snapshot` as its stored
    /// state, as 0.16 left it in its first slot: the log's start writes it
    /// again as an image of this build's, which the caller takes out of
    /// the counts with [`Counts::since`].
    pub fn seed_audit(&self, snapshot: &AuditLogSnapshot) {
        let image = audit_log::encode(snapshot).expect("the seed encodes");
        match &self.seed {
            Seed::Memory(files) => {
                // Through a storage of its own, closed before the log's
                // opens the same files.
                let seeding = MemoryLogStorage::new(files.clone());
                let most = image.len().max(TRANSACTIONS_OFFSET);
                let limits = LogLimits::new(most, most).expect("the seed's limits");
                let blank = new_journal(snapshot.object_identifier);
                seeding.open(&blank, limits).expect("the seed opens");
                seeding.begin_image(0).expect("the seed begins");
                seeding.write_image(&image).expect("the seed is written");
                seeding.finish_image().expect("the seed is finished");
                seeding.close();
            }
            Seed::File(base) => {
                let mut slot = base.as_os_str().to_os_string();
                slot.push(".slot0");
                std::fs::write(slot, image).expect("the seed is written");
            }
        }
    }

    /// What it has taken so far.
    pub fn counts(&self) -> Counts {
        *self.counts.locked()
    }

    /// What a log with a journal has handed it so far, by kind.
    pub fn journal_counts(&self) -> JournalCounts {
        *self.journal.locked()
    }

    /// Start [`Counts::longest_commit`] again from zero.
    pub fn clear_longest(&self) {
        self.counts.locked().longest_commit = Duration::ZERO;
    }

    /// Block until `syncs` syncs in all have landed. A Trend, Event or
    /// Trend-Multiple log is waited for with [`DurableLog::settle`].
    /// Panics once a storage call has failed, which would leave the wait
    /// without an end.
    pub fn wait_for(&self, syncs: u64) -> Counts {
        let mut counts = self.counts.locked();
        while counts.syncs < syncs {
            assert_eq!(counts.failures, 0, "a storage call failed");
            counts = self.landed.wait_locked(counts);
        }
        *counts
    }
}

/// Where a seed goes.
enum Seed {
    Memory(MemoryLogFiles),
    File(PathBuf),
}

/// What one call of a log with a journal adds to the counts.
#[derive(Clone, Copy, Default)]
struct Step {
    octets: usize,
    sync: bool,
    image: bool,
}

impl CountingStorage {
    /// Time `call` on the log's storage and count it as `step`.
    fn step(
        &self,
        step: Step,
        call: impl FnOnce(&dyn LogStorage) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let started = Instant::now();
        let result = call(&*self.log);
        let took = started.elapsed();
        let mut counts = self.counts.locked();
        match &result {
            Ok(()) => {
                counts.syncs += u64::from(step.sync);
                counts.images += u64::from(step.image);
                counts.octets += step.octets as u64;
                counts.commit_time += took;
                counts.longest_commit = counts.longest_commit.max(took);
            }
            Err(error) => {
                counts.failures += 1;
                eprintln!("A counted storage call failed: {error}");
            }
        }
        self.landed.notify_all();
        result
    }
}

impl LogStorage for CountingStorage {
    fn open(
        &self,
        blank_journal: &[u8; TRANSACTIONS_OFFSET],
        limits: LogLimits,
    ) -> Result<LogOpened, Error> {
        self.log.open(blank_journal, limits)
    }

    fn read(&self, part: LogPart, offset: usize, buffer: &mut [u8]) -> Result<usize, Error> {
        self.log.read(part, offset, buffer)
    }

    fn append(&self, transactions: &[u8]) -> Result<(), Error> {
        let octets = transactions.len();
        self.step(
            Step {
                octets,
                ..Step::default()
            },
            |log| log.append(transactions),
        )
        .inspect(|()| {
            let mut journal = self.journal.locked();
            journal.transactions += 1;
            journal.transaction_octets += octets as u64;
        })
    }

    fn sync(&self) -> Result<(), Error> {
        self.step(
            Step {
                sync: true,
                ..Step::default()
            },
            |log| log.sync(),
        )
        .inspect(|()| self.journal.locked().journal_syncs += 1)
    }

    fn cut_journal(&self, len: usize) -> Result<(), Error> {
        self.step(
            Step {
                sync: true,
                ..Step::default()
            },
            |log| log.cut_journal(len),
        )
    }

    fn begin_image(&self, spare: usize) -> Result<(), Error> {
        self.step(Step::default(), |log| log.begin_image(spare))
    }

    fn write_image(&self, chunk: &[u8]) -> Result<(), Error> {
        let octets = chunk.len();
        self.step(
            Step {
                octets,
                ..Step::default()
            },
            |log| log.write_image(chunk),
        )
        .inspect(|()| self.journal.locked().image_octets += octets as u64)
    }

    fn finish_image(&self) -> Result<(), Error> {
        let step = Step {
            sync: true,
            image: true,
            ..Step::default()
        };
        self.step(step, |log| log.finish_image())
    }

    fn abandon_image(&self) -> Result<(), Error> {
        self.step(Step::default(), |log| log.abandon_image())
    }

    fn empty_journal(&self, mark: &[u8; MARK_LEN]) -> Result<(), Error> {
        let step = Step {
            octets: MARK_LEN,
            sync: true,
            ..Step::default()
        };
        self.step(step, |log| log.empty_journal(mark))
            .inspect(|()| self.journal.locked().empties += 1)
    }

    fn keep_damaged(&self, most: usize) -> Result<(), Error> {
        self.log.keep_damaged(most)
    }

    fn close(&self) {
        self.log.close();
    }
}

/// A directory under the system's temporary directory, removed on drop.
pub struct TempDir(PathBuf);

impl TempDir {
    /// A new empty directory named for `what`, this process and a counter.
    pub fn new(what: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "rusty-bacnet-{what}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create a temporary directory");
        Self(path)
    }

    /// `name` inside it.
    pub fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The date the records carry: Friday 11 December 2026.
fn date() -> Date {
    Date {
        year: 126,
        month: 12,
        day: 11,
        day_of_week: 5,
    }
}

/// Record `index`'s time of day, a second apart.
fn time(index: u32) -> Time {
    Time {
        hour: (index / 3_600 % 24) as u8,
        minute: (index / 60 % 60) as u8,
        second: (index % 60) as u8,
        hundredths: 0,
    }
}

fn oid(kind: ObjectType, instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(kind, instance).expect("a valid identifier")
}

/// A REAL value encoded as an application-tagged REAL.
fn tagged_real(value: f32) -> Vec<u8> {
    let mut octets = vec![0x44];
    octets.extend_from_slice(&value.to_be_bytes());
    octets
}

/// A wall clock that always reads the records' date at noon.
pub struct FixedClock;

impl ClockReader for FixedClock {
    fn read_clock(&self) -> Option<ClockFrame> {
        Some(ClockFrame {
            local_date: date(),
            local_time: time(12 * 3_600),
            utc_offset: 0,
            daylight_savings_status: false,
        })
    }
}

/// Bind [`FixedClock`] to `object`, as a database binds its Device's clock.
pub fn bind_fixed_clock(object: &mut dyn Timed) {
    object.bind_clocks(&Clocks::new(Some(Arc::new(FixedClock)), None, None));
}

/// A durable Trend Log, Event Log or Trend Log Multiple, as the suite and
/// the stress scenario drive them.
pub trait DurableLog: Sized + Timed {
    /// Its record family.
    type Record;
    /// Its name in benchmark ids: `trend_log`, `event_log` or
    /// `trend_log_multiple`.
    const NAME: &'static str;

    /// Instance `instance` with `buffer_size` records, kept in `storage`,
    /// or why the log refuses that size.
    fn try_open(
        instance: u32,
        buffer_size: u32,
        storage: Arc<CountingStorage>,
    ) -> Result<Self, Error>;
    /// [`try_open`](Self::try_open), for a size known to be durable.
    fn open(instance: u32, buffer_size: u32, storage: Arc<CountingStorage>) -> Self {
        Self::try_open(instance, buffer_size, storage).expect("a durable log of this size")
    }
    /// Record `index` of this family.
    fn record(index: u32) -> Self::Record;
    /// Append `record`, as the log's `add_record` does.
    fn append(&mut self, record: Self::Record);
    /// Set when the log synchronizes its journal.
    fn cadence(&mut self, cadence: LogCommitCadence);
    /// Synchronize whatever the log has journaled and not synchronized,
    /// and wait until its writer has nothing left to do.
    fn settle(&mut self);
}

/// [`DurableLog::settle`] for a log object.
fn settle(log: &mut dyn DurableWrites) {
    if let Some(wait) = log.settle_forgotten_writes() {
        wait.block();
    }
}

impl DurableLog for TrendLogObject {
    type Record = BACnetLogRecord;
    const NAME: &'static str = "trend_log";

    fn try_open(
        instance: u32,
        buffer_size: u32,
        storage: Arc<CountingStorage>,
    ) -> Result<Self, Error> {
        Self::with_storage(instance, format!("TL-{instance}"), buffer_size, storage)
    }

    /// A REAL sample with its status flags: 22 octets encoded.
    fn record(index: u32) -> BACnetLogRecord {
        BACnetLogRecord {
            date: date(),
            time: time(index),
            log_datum: LogDatum::RealValue(20.0 + (index % 100) as f32 * 0.1),
            status_flags: Some(StatusFlags::empty()),
        }
    }

    fn append(&mut self, record: BACnetLogRecord) {
        self.add_record(record).expect("the log takes the record");
    }

    fn cadence(&mut self, cadence: LogCommitCadence) {
        self.set_commit_cadence(cadence)
            .expect("a log with storage");
    }

    fn settle(&mut self) {
        settle(self);
    }
}

impl DurableLog for EventLogObject {
    type Record = BACnetEventLogRecord;
    const NAME: &'static str = "event_log";

    fn try_open(
        instance: u32,
        buffer_size: u32,
        storage: Arc<CountingStorage>,
    ) -> Result<Self, Error> {
        Self::with_storage(instance, format!("EL-{instance}"), buffer_size, storage)
    }

    /// A high-limit alarm from an Analog Input, with its message text and
    /// event values, as intrinsic reporting builds one.
    fn record(index: u32) -> BACnetEventLogRecord {
        BACnetEventLogRecord {
            date: date(),
            time: time(index),
            log_datum: EventLogDatum::Notification(EventNotificationRequest {
                process_identifier: 1,
                initiating_device_identifier: oid(ObjectType::DEVICE, 1),
                event_object_identifier: oid(ObjectType::ANALOG_INPUT, index % 100 + 1),
                timestamp: BACnetTimeStamp::DateTime {
                    date: date(),
                    time: time(index),
                },
                notification_class: 1,
                priority: 100,
                event_type: EventType::OUT_OF_RANGE,
                message_text: Some("High limit exceeded".into()),
                notify_type: NotifyType::ALARM,
                ack_required: true,
                from_state: EventState::NORMAL,
                to_state: EventState::HIGH_LIMIT,
                event_values: Some(NotificationParameters::OutOfRange {
                    exceeding_value: 81.5,
                    status_flags: StatusFlags::IN_ALARM,
                    deadband: 1.0,
                    exceeded_limit: 80.0,
                }),
            }),
        }
    }

    fn append(&mut self, record: BACnetEventLogRecord) {
        self.add_record(record).expect("the log takes the record");
    }

    fn cadence(&mut self, cadence: LogCommitCadence) {
        self.set_commit_cadence(cadence)
            .expect("a log with storage");
    }

    fn settle(&mut self) {
        settle(self);
    }
}

impl DurableLog for TrendLogMultipleObject {
    type Record = BACnetLogMultipleRecord;
    const NAME: &'static str = "trend_log_multiple";

    fn try_open(
        instance: u32,
        buffer_size: u32,
        storage: Arc<CountingStorage>,
    ) -> Result<Self, Error> {
        Self::with_storage(instance, format!("TLM-{instance}"), buffer_size, storage)
    }

    /// Four REAL samples.
    fn record(index: u32) -> BACnetLogMultipleRecord {
        let value = 20.0 + (index % 100) as f32 * 0.1;
        BACnetLogMultipleRecord {
            date: date(),
            time: time(index),
            log_data: LogData::Values(vec![LogValue::RealValue(value); 4]),
        }
    }

    fn append(&mut self, record: BACnetLogMultipleRecord) {
        self.add_record(record).expect("the log takes the record");
    }

    fn cadence(&mut self, cadence: LogCommitCadence) {
        self.set_commit_cadence(cadence)
            .expect("a log with storage");
    }

    fn settle(&mut self) {
        settle(self);
    }
}

/// Log `instance` of kind `L` on `storage`, full: `buffer_size` records
/// appended with the cadence off, then one more, everything synchronized
/// and the writer idle, and the default cadence (100 records or 60
/// seconds) set. The next sync by count is 100 records on. Returns the log
/// and the index of the next record.
pub fn filled<L: DurableLog>(
    instance: u32,
    buffer_size: u32,
    storage: &Arc<CountingStorage>,
) -> (L, u32) {
    let mut log = L::open(instance, buffer_size, Arc::clone(storage));
    log.cadence(LogCommitCadence {
        records: 0,
        interval: Duration::ZERO,
    });
    for index in 0..=buffer_size {
        log.append(L::record(index));
    }
    log.settle();
    log.cadence(LogCommitCadence::default());
    (log, buffer_size + 1)
}

/// Whether a log of kind `L` can keep `buffer_size` records durably: the
/// log's own refusal when it can't.
pub fn check_durable<L: DurableLog>(buffer_size: u32) -> Result<(), Error> {
    L::try_open(1, buffer_size, CountingStorage::memory()).map(drop)
}

/// Audit Log record `index`: the target device's own record of a
/// WriteProperty to an Analog Value's Present_Value at priority 8, with the
/// value written and the one it replaced. It carries only the target's
/// timestamp, so no incoming notification that also carries only that one
/// is merged into it: a batch of them scans every record and appends.
pub fn audit_notification(index: u32) -> BACnetAuditNotification {
    let value = 20.0 + (index % 100) as f32 * 0.5;
    BACnetAuditNotification {
        source_timestamp: None,
        target_timestamp: Some(BACnetTimeStamp::DateTime {
            date: date(),
            time: time(index),
        }),
        source_device: BACnetRecipient::Device(oid(ObjectType::DEVICE, 100)),
        source_object: None,
        operation: AuditOperation::WRITE,
        source_comment: None,
        target_comment: None,
        invoke_id: Some((index % 256) as u8),
        source_user_id: Some(1),
        source_user_role: Some(1),
        target_device: BACnetRecipient::Device(oid(ObjectType::DEVICE, 1)),
        target_object: Some(oid(ObjectType::ANALOG_VALUE, index % 100 + 1)),
        target_property: Some(AuditPropertyReference {
            property_identifier: PropertyIdentifier::PRESENT_VALUE,
            property_array_index: None,
        }),
        target_priority: Some(8),
        target_value: Some(tagged_real(value)),
        current_value: Some(tagged_real(value - 0.5)),
        result: None,
    }
}

/// [`audit_notification`] `index` as the record the log keeps.
pub fn audit_record(index: u32) -> BACnetAuditLogRecord {
    BACnetAuditLogRecord {
        timestamp: (date(), time(index)),
        datum: BACnetAuditLogDatum::AuditNotification(audit_notification(index)),
    }
}

/// Audit Log `instance` on `storage`, full: `buffer_size` records, seeded
/// into storage as the state the log loads when it opens, so filling it
/// costs no commit, rather than one per record. [`FixedClock`] is bound, so
/// it takes notification batches. Returns the log and the index of the next
/// record.
pub fn audit_filled(
    instance: u32,
    buffer_size: u32,
    storage: &Arc<CountingStorage>,
) -> (AuditLogObject, u32) {
    let object_identifier = oid(ObjectType::AUDIT_LOG, instance);
    let snapshot = AuditLogSnapshot {
        object_identifier,
        generation: 1,
        capacity: buffer_size,
        log_enable: true,
        total_record_count: u64::from(buffer_size),
        records: (1..=buffer_size)
            .map(|number| BACnetAuditLogRecordResult {
                sequence_number: u64::from(number),
                record: audit_record(number),
            })
            .collect(),
        completed_receipts: Vec::new(),
        description: None,
    };
    storage.seed_audit(&snapshot);
    let mut log = AuditLogObject::new(
        instance,
        format!("AL-{instance}"),
        buffer_size,
        Arc::clone(storage) as Arc<dyn LogStorage>,
        LockPolicy::Require,
    )
    .expect("the Audit Log opens");
    assert_eq!(log.records().len(), buffer_size as usize);
    bind_fixed_clock(&mut log);
    (log, buffer_size + 1)
}
