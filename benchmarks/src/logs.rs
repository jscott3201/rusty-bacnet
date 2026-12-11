//! Durable logs for the `log_persistence` suite, its octets test and the
//! `stress-test logs` scenario (#2921): a storage that counts what each
//! commit writes, the four durable log kinds filled to a given size, and the
//! records they take.
//!
//! The storage keeps a log's two slots in memory, encoding them with the
//! public snapshot codecs as the file backends do, or hands them to those
//! file backends and counts the slot files' sizes. Either way it counts
//! commits, octets and the time each commit took on the writer thread.
//!
//! A commit queued while an earlier one still waits for the writer replaces
//! it, so a caller that counts commits waits for each one before queuing
//! the next.
#![allow(clippy::print_stderr)] // a failed commit is reported on the console

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use bacnet_objects::audit::{
    AuditLogObject, AuditLogPersistence, AuditLogSnapshot, FileAuditLogPersistence,
};
use bacnet_objects::clock::{ClockFrame, ClockReader};
use bacnet_objects::event_log::EventLogObject;
use bacnet_objects::log_persistence::{
    FileLogPersistence, LogCommitCadence, LogPersistence, LogSnapshot,
};
use bacnet_objects::snapshot::{audit_log, log};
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
    /// Commits that returned `Ok`.
    pub commits: u64,
    /// Octets those commits wrote: each slot as encoded, or the slot file's
    /// size after the write.
    pub octets: u64,
    /// Time spent in those commits, on the writer thread.
    pub commit_time: Duration,
    /// The longest of them (see [`since`](Self::since)).
    pub longest_commit: Duration,
    /// Commits that failed.
    pub failures: u64,
}

impl Counts {
    /// What was taken between `earlier` and this; the longest commit is
    /// this one's, since the storage started or last
    /// [cleared it](CountingStorage::clear_longest).
    pub fn since(&self, earlier: &Counts) -> Counts {
        Counts {
            commits: self.commits - earlier.commits,
            octets: self.octets - earlier.octets,
            commit_time: self.commit_time - earlier.commit_time,
            longest_commit: self.longest_commit,
            failures: self.failures - earlier.failures,
        }
    }
}

enum Backend {
    /// The two slots, as the codec encodes them.
    Memory(Mutex<[Option<Vec<u8>>; 2]>),
    /// The stack's file backends at one base path; a log uses one of them.
    File {
        log: FileLogPersistence,
        audit: FileAuditLogPersistence,
    },
}

/// One log's storage, counting each commit. See the module comment.
pub struct CountingStorage {
    backend: Backend,
    counts: Mutex<Counts>,
    landed: Condvar,
}

impl CountingStorage {
    /// Slots in memory.
    pub fn memory() -> Arc<Self> {
        Self::with(Backend::Memory(Mutex::new([None, None])))
    }

    /// Slots in files at `base.slot0` and `base.slot1`, through the file
    /// backends: each commit writes its slot and calls `File::sync_all` on it.
    pub fn file(base: &Path) -> Arc<Self> {
        Self::with(Backend::File {
            log: FileLogPersistence::new(base).expect("a base path"),
            audit: FileAuditLogPersistence::new(base).expect("a base path"),
        })
    }

    fn with(backend: Backend) -> Arc<Self> {
        Arc::new(Self {
            backend,
            counts: Mutex::new(Counts::default()),
            landed: Condvar::new(),
        })
    }

    /// What it has taken so far.
    pub fn counts(&self) -> Counts {
        *self.counts.locked()
    }

    /// Start [`Counts::longest_commit`] again from zero.
    pub fn clear_longest(&self) {
        self.counts.locked().longest_commit = Duration::ZERO;
    }

    /// Block until `commits` commits in all have landed. Panics once a
    /// commit has failed, which would leave the wait without an end.
    pub fn wait_for(&self, commits: u64) -> Counts {
        let mut counts = self.counts.locked();
        while counts.commits < commits {
            assert_eq!(counts.failures, 0, "a commit failed");
            counts = self.landed.wait_locked(counts);
        }
        *counts
    }

    /// Count a commit that took `took` and wrote `octets`, or failed.
    fn count(&self, octets: Result<u64, Error>, took: Duration) -> Result<(), Error> {
        let mut counts = self.counts.locked();
        match &octets {
            Ok(octets) => {
                counts.commits += 1;
                counts.octets += octets;
                counts.commit_time += took;
                counts.longest_commit = counts.longest_commit.max(took);
            }
            Err(error) => {
                counts.failures += 1;
                eprintln!("A counted commit failed: {error}");
            }
        }
        self.landed.notify_all();
        octets.map(drop)
    }

    fn keep(&self, generation: u64, octets: Vec<u8>) -> u64 {
        let Backend::Memory(slots) = &self.backend else {
            unreachable!("only the memory backend keeps octets");
        };
        let len = octets.len() as u64;
        slots.locked()[(generation % 2) as usize] = Some(octets);
        len
    }

    fn slots(&self) -> [Option<Vec<u8>>; 2] {
        match &self.backend {
            Backend::Memory(slots) => slots.locked().clone(),
            Backend::File { .. } => [None, None],
        }
    }
}

/// The size of the slot file at `path`.
fn file_len(path: &Path) -> Result<u64, Error> {
    Ok(std::fs::metadata(path)?.len())
}

impl<R> LogPersistence<R> for CountingStorage
where
    R: log::LogRecord,
    FileLogPersistence: LogPersistence<R>,
{
    fn load(&self, expected: ObjectIdentifier) -> Result<Option<LogSnapshot<R>>, Error> {
        if let Backend::File { log, .. } = &self.backend {
            return log.load(expected);
        }
        let slots = self.slots();
        let newest = log::newest::<R>(expected, [slots[0].as_deref(), slots[1].as_deref()])?;
        Ok(newest.map(|newest| newest.snapshot))
    }

    fn commit(&self, snapshot: &LogSnapshot<R>) -> Result<(), Error> {
        let started = Instant::now();
        let octets = match &self.backend {
            Backend::Memory(_) => log::encode(snapshot)
                .map_err(Error::from)
                .map(|octets| self.keep(snapshot.generation, octets)),
            Backend::File { log, .. } => log
                .commit(snapshot)
                .and_then(|()| file_len(&log.slot_paths()[(snapshot.generation % 2) as usize])),
        };
        self.count(octets, started.elapsed())
    }
}

impl AuditLogPersistence for CountingStorage {
    fn load(&self, expected: ObjectIdentifier) -> Result<Option<AuditLogSnapshot>, Error> {
        if let Backend::File { audit, .. } = &self.backend {
            return audit.load(expected);
        }
        let slots = self.slots();
        let newest = audit_log::newest(expected, [slots[0].as_deref(), slots[1].as_deref()])?;
        Ok(newest.map(|newest| newest.snapshot))
    }

    fn commit(&self, snapshot: &AuditLogSnapshot) -> Result<(), Error> {
        let started = Instant::now();
        let octets = match &self.backend {
            Backend::Memory(_) => audit_log::encode(snapshot)
                .map_err(Error::from)
                .map(|octets| self.keep(snapshot.generation, octets)),
            Backend::File { audit, .. } => audit
                .commit(snapshot)
                .and_then(|()| file_len(&audit.slot_paths()[(snapshot.generation % 2) as usize])),
        };
        self.count(octets, started.elapsed())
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

    /// Instance `instance` with `buffer_size` records, kept in `storage`.
    fn open(instance: u32, buffer_size: u32, storage: Arc<CountingStorage>) -> Self;
    /// Record `index` of this family.
    fn record(index: u32) -> Self::Record;
    /// Append `record`, as the log's `add_record` does.
    fn append(&mut self, record: Self::Record);
    /// Set when the log commits.
    fn cadence(&mut self, cadence: LogCommitCadence);
}

impl DurableLog for TrendLogObject {
    type Record = BACnetLogRecord;
    const NAME: &'static str = "trend_log";

    fn open(instance: u32, buffer_size: u32, storage: Arc<CountingStorage>) -> Self {
        Self::with_persistence(instance, format!("TL-{instance}"), buffer_size, storage)
            .expect("a durable Trend Log")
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
        self.set_commit_cadence(cadence);
    }
}

impl DurableLog for EventLogObject {
    type Record = BACnetEventLogRecord;
    const NAME: &'static str = "event_log";

    fn open(instance: u32, buffer_size: u32, storage: Arc<CountingStorage>) -> Self {
        Self::with_persistence(instance, format!("EL-{instance}"), buffer_size, storage)
            .expect("a durable Event Log")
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
        self.set_commit_cadence(cadence);
    }
}

impl DurableLog for TrendLogMultipleObject {
    type Record = BACnetLogMultipleRecord;
    const NAME: &'static str = "trend_log_multiple";

    fn open(instance: u32, buffer_size: u32, storage: Arc<CountingStorage>) -> Self {
        Self::with_persistence(instance, format!("TLM-{instance}"), buffer_size, storage)
            .expect("a durable Trend Log Multiple")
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
        self.set_commit_cadence(cadence);
    }
}

/// Log `instance` of kind `L` on `storage`, full: `buffer_size` records
/// appended with the cadence off, then the default cadence (100 records or
/// 60 seconds) and one more record, whose commit has landed when this
/// returns. The next commit by count is 100 records on. Returns the log and
/// the index of the next record.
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
    for index in 0..buffer_size {
        log.append(L::record(index));
    }
    log.cadence(LogCommitCadence::default());
    let before = storage.counts().commits;
    log.append(L::record(buffer_size));
    storage.wait_for(before + 1);
    (log, buffer_size + 1)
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

/// Audit Log `instance` on `storage`, full: `buffer_size` records, put in
/// storage as one snapshot before the log opens and loads it, so filling it
/// costs one commit, not one per record. [`FixedClock`] is bound, so it
/// takes notification batches. Returns the log and the index of the next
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
    AuditLogPersistence::commit(&**storage, &snapshot).expect("storage takes the snapshot");
    let mut log = AuditLogObject::new(
        instance,
        format!("AL-{instance}"),
        buffer_size,
        Arc::clone(storage) as Arc<dyn AuditLogPersistence>,
    )
    .expect("the Audit Log opens");
    assert_eq!(log.records().len(), buffer_size as usize);
    bind_fixed_clock(&mut log);
    (log, buffer_size + 1)
}
