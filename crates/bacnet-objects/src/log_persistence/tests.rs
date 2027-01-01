//! The image codec and how a start chooses an image (#1541, #2921), and
//! helpers the reopen, cadence and journal tests share.

#[cfg(feature = "std")]
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use bacnet_types::constructed::{
    BACnetDeviceObjectPropertyReference, BACnetEventLogRecord, BACnetLogRecord, EventLogDatum,
    LogDatum,
};
#[cfg(feature = "std")]
use bacnet_types::constructed::{BACnetLogMultipleRecord, LogData, LogValue};
#[cfg(feature = "std")]
use bacnet_types::enums::LoggingType;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::error::Error;
use bacnet_types::primitives::{Date, ObjectIdentifier, Time};

use super::codec::MAX_SNAPSHOT_BYTES;
use super::codec::SnapshotRecord;
use super::storage::{Faults, FaultyLogStorage};
use super::store::DurableLog;
use super::store::logs::Logs;
use super::store::replay::{Recovered, SlotRead, recover};
use super::*;
#[cfg(feature = "std")]
use crate::clock::UNSPECIFIED_DATE_TIME;
use crate::clock::{ClockFrame, ClockReader};
#[cfg(feature = "std")]
use crate::durable::crc32;

// std: the file backend.
#[cfg(feature = "std")]
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A fresh base path in its own temporary directory, removed on drop.
// std: the file backend.
#[cfg(feature = "std")]
pub(super) struct TempBase(PathBuf);

// std: the file backend.
#[cfg(feature = "std")]
impl TempBase {
    pub(super) fn new(label: &str) -> Self {
        let serial = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rusty-bacnet-log-{label}-{}-{serial}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir.join("state"))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

// std: the file backend.
#[cfg(feature = "std")]
impl Drop for TempBase {
    fn drop(&mut self) {
        if let Some(parent) = self.0.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }
}

/// Storage in memory that counts what its log asks of it, fails a step on
/// request, and can say what a power loss would leave. It can be opened
/// again once the log before has been dropped, as a restart opens the
/// same files; the counts run on.
pub(crate) struct Counted {
    /// The storage of the log now open, and its faults.
    inner: Mutex<Option<(FaultyLogStorage, Faults)>>,
    pub(crate) files: MemoryLogFiles,
    appends: AtomicU64,
    syncs: AtomicU64,
    images: AtomicU64,
    empties: AtomicU64,
    closes: AtomicU64,
    /// Faults for the next storage opened: the step it stops dead before,
    /// and the step it fails once.
    armed: Mutex<(Option<usize>, Option<usize>)>,
    /// Every number handed to storage, in order, whether or not the call
    /// came back: each transaction's, and each image's generation.
    numbers: Mutex<Vec<u64>>,
    /// An image was begun and its first part is still to come.
    image_begun: std::sync::atomic::AtomicBool,
    /// Held by a test to keep the writer inside an append.
    gate: Mutex<()>,
    /// Whether the writer has come to an append, and the wait for it.
    at_gate: (Mutex<bool>, std::sync::Condvar),
    /// What the next opens report in place of the memory backend's
    /// `Locked`: a backend of the application's own speaking for itself.
    declares: Mutex<Option<WriterExclusion>>,
}

impl Counted {
    /// A storage on files that hold nothing.
    pub(crate) fn new() -> Arc<Self> {
        Self::on(&MemoryLogFiles::new())
    }

    /// A storage on `files`.
    pub(crate) fn on(files: &MemoryLogFiles) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(None),
            files: files.clone(),
            appends: AtomicU64::new(0),
            syncs: AtomicU64::new(0),
            images: AtomicU64::new(0),
            empties: AtomicU64::new(0),
            closes: AtomicU64::new(0),
            armed: Mutex::new((None, None)),
            numbers: Mutex::new(Vec::new()),
            image_begun: std::sync::atomic::AtomicBool::new(false),
            gate: Mutex::new(()),
            at_gate: (Mutex::new(false), std::sync::Condvar::new()),
            declares: Mutex::new(None),
        })
    }

    /// Have every later open report `exclusion`.
    pub(crate) fn declare(&self, exclusion: WriterExclusion) {
        *self.declares.lock().unwrap() = Some(exclusion);
    }

    /// The next storage opened stops dead before changing step `step`,
    /// counted from its open.
    pub(crate) fn arm_crash(&self, step: usize) {
        self.armed.lock().unwrap().0 = Some(step);
    }

    /// The next storage opened fails changing step `step` once, counted
    /// from its open.
    pub(crate) fn arm_fail(&self, step: usize) {
        self.armed.lock().unwrap().1 = Some(step);
    }

    /// Every number handed to storage so far, in order.
    pub(crate) fn numbers(&self) -> Vec<u64> {
        self.numbers.lock().unwrap().clone()
    }

    /// Keep the writer from appending while the guard lives.
    #[cfg(feature = "std")]
    pub(crate) fn hold_appends(&self) -> std::sync::MutexGuard<'_, ()> {
        self.gate.lock().unwrap()
    }

    /// Block until the writer has come to an append, which
    /// [`hold_appends`](Self::hold_appends) then keeps it in.
    #[cfg(feature = "std")]
    pub(crate) fn wait_for_a_held_append(&self) {
        let (reached, signal) = &self.at_gate;
        let mut reached = reached.lock().unwrap();
        while !*reached {
            reached = signal.wait(reached).unwrap();
        }
    }

    fn with<T>(&self, call: impl FnOnce(&FaultyLogStorage) -> T) -> T {
        let inner = self.inner.lock().unwrap();
        call(&inner.as_ref().expect("the storage was opened").0)
    }

    /// The faults of the storage now open.
    pub(crate) fn faults(&self) -> Faults {
        let inner = self.inner.lock().unwrap();
        inner.as_ref().expect("the storage was opened").1.clone()
    }

    /// Appends that succeeded.
    pub(crate) fn appends(&self) -> u64 {
        self.appends.load(Ordering::SeqCst)
    }

    /// Journal syncs that succeeded.
    pub(crate) fn syncs(&self) -> u64 {
        self.syncs.load(Ordering::SeqCst)
    }

    /// Images finished: a new log's first open writes the first.
    pub(crate) fn images(&self) -> u64 {
        self.images.load(Ordering::SeqCst)
    }

    /// Times the journal was emptied.
    pub(crate) fn empties(&self) -> u64 {
        self.empties.load(Ordering::SeqCst)
    }

    /// Times the log closed the storage.
    pub(crate) fn closes(&self) -> u64 {
        self.closes.load(Ordering::SeqCst)
    }

    /// Fail the next step that changes anything, once.
    pub(crate) fn fail_next(&self) {
        let faults = self.faults();
        faults.fail_at(faults.steps());
    }

    /// What a start would serve from the files as they stand.
    pub(crate) fn stored<R: SnapshotRecord>(&self, object: ObjectIdentifier) -> LogSnapshot<R> {
        served_from(&self.files, object)
    }

    /// What a start would serve after a power loss now, in every state
    /// the loss may leave: the fewest and the most records counted.
    pub(crate) fn after_power_loss<R: SnapshotRecord>(
        &self,
        object: ObjectIdentifier,
    ) -> (u32, u32) {
        let totals: Vec<u32> = self
            .faults()
            .crash_states()
            .iter()
            .map(|state| served_from::<R>(&state.files, object).total_record_count)
            .collect();
        (
            totals.iter().copied().min().expect("a state"),
            totals.iter().copied().max().expect("a state"),
        )
    }
}

/// What a start reads from `files`.
pub(super) fn recovered<R: SnapshotRecord>(
    files: &MemoryLogFiles,
    object: ObjectIdentifier,
) -> Result<Recovered<Logs<R>>, bacnet_types::error::PersistenceError> {
    let slots = [files.slot(0), files.slot(1)];
    let journal = files.journal().unwrap_or_default();
    let [first, second] = &slots;
    recover(
        object,
        [
            SlotRead::of(first.as_deref(), MAX_SNAPSHOT_BYTES),
            SlotRead::of(second.as_deref(), MAX_SNAPSHOT_BYTES),
        ],
        Some(&journal),
    )
}

/// The state a start would serve from `files`; panics when it would
/// serve none.
pub(super) fn served_from<R: SnapshotRecord>(
    files: &MemoryLogFiles,
    object: ObjectIdentifier,
) -> LogSnapshot<R> {
    recovered(files, object)
        .expect("storage a start takes")
        .snapshot
        .expect("an image")
}

impl LogStorage for Counted {
    fn open(
        &self,
        blank_journal: &[u8; crate::snapshot::journal::TRANSACTIONS_OFFSET],
        limits: LogLimits,
    ) -> Result<LogOpened, Error> {
        // A new storage on the same files, as a restart makes one, in
        // place of the one a log dropped before held.
        *self.inner.lock().unwrap() = None;
        let faults = Faults::new(&self.files);
        let (crash, fail) = core::mem::take(&mut *self.armed.lock().unwrap());
        if let Some(step) = crash {
            faults.crash_at(step);
        }
        if let Some(step) = fail {
            faults.fail_at(step);
        }
        let storage = FaultyLogStorage::new(&faults);
        let mut opened = storage.open(blank_journal, limits);
        if let (Ok(opened), Some(declared)) = (&mut opened, *self.declares.lock().unwrap()) {
            opened.exclusion = declared;
        }
        *self.inner.lock().unwrap() = Some((storage, faults));
        opened
    }

    fn read(&self, part: LogPart, offset: usize, buffer: &mut [u8]) -> Result<usize, Error> {
        self.with(|storage| storage.read(part, offset, buffer))
    }

    fn append(&self, transactions: &[u8]) -> Result<(), Error> {
        *self.at_gate.0.lock().unwrap() = true;
        self.at_gate.1.notify_all();
        let _gate = self.gate.lock().unwrap();
        self.numbers.lock().unwrap().extend(
            crate::snapshot::journal::transactions_after(transactions, 0)
                .map(|transaction| transaction.number()),
        );
        self.with(|storage| storage.append(transactions))?;
        self.appends.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn sync(&self) -> Result<(), Error> {
        self.with(|storage| storage.sync())?;
        self.syncs.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn cut_journal(&self, len: usize) -> Result<(), Error> {
        self.with(|storage| storage.cut_journal(len))
    }

    fn begin_image(&self, spare: usize) -> Result<(), Error> {
        self.image_begun.store(true, Ordering::SeqCst);
        self.with(|storage| storage.begin_image(spare))
    }

    fn write_image(&self, chunk: &[u8]) -> Result<(), Error> {
        if self.image_begun.swap(false, Ordering::SeqCst)
            && let Some(generation) = chunk.get(14..22)
        {
            let generation = u64::from_be_bytes(generation.try_into().unwrap());
            self.numbers.lock().unwrap().push(generation);
        }
        self.with(|storage| storage.write_image(chunk))
    }

    fn finish_image(&self) -> Result<(), Error> {
        self.with(|storage| storage.finish_image())?;
        self.images.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn abandon_image(&self) -> Result<(), Error> {
        self.with(|storage| storage.abandon_image())
    }

    fn empty_journal(&self, mark: &[u8; crate::snapshot::journal::MARK_LEN]) -> Result<(), Error> {
        self.with(|storage| storage.empty_journal(mark))?;
        self.empties.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn keep_damaged(&self, most: usize) -> Result<(), Error> {
        self.with(|storage| storage.keep_damaged(most))
    }

    fn close(&self) {
        // The storage stays, closed, for its counts and faults; the next
        // open makes a new one on the same files.
        if let Some((storage, _)) = &*self.inner.lock().unwrap() {
            storage.close();
        }
        self.closes.fetch_add(1, Ordering::SeqCst);
    }
}

/// Wait for every storage call the log has queued.
pub(super) fn settled(log: &mut impl DurableLog) {
    log.durable_parts().0.expect("storage").idle().block();
}

pub(super) const DATE: Date = Date {
    year: 126,
    month: 10,
    day: 20,
    day_of_week: 2,
};

pub(super) fn at(hour: u8) -> Time {
    Time {
        hour,
        minute: 15,
        second: 0,
        hundredths: 0,
    }
}

/// A valid clock reading `DATE` at `at(hour)`.
pub(super) struct HandClock(pub(super) Mutex<Option<ClockFrame>>);

impl HandClock {
    pub(super) fn at(hour: u8) -> Arc<Self> {
        let clock = Arc::new(Self(Mutex::new(None)));
        clock.set(Some(hour));
        clock
    }

    pub(super) fn set(&self, hour: Option<u8>) {
        *self.0.lock().unwrap() = hour.map(|hour| ClockFrame {
            local_date: DATE,
            local_time: at(hour),
            utc_offset: 0,
            daylight_savings_status: false,
        });
    }
}

impl ClockReader for HandClock {
    fn read_clock(&self) -> Option<ClockFrame> {
        *self.0.lock().unwrap()
    }
}

pub(super) fn trend_record(hour: u8) -> BACnetLogRecord {
    BACnetLogRecord {
        date: DATE,
        time: at(hour),
        log_datum: LogDatum::RealValue(f32::from(hour) + 0.5),
        status_flags: None,
    }
}

pub(super) fn event_record(hour: u8) -> BACnetEventLogRecord {
    BACnetEventLogRecord {
        date: DATE,
        time: at(hour),
        log_datum: EventLogDatum::TimeChange(f32::from(hour)),
    }
}

// std: the file backend.
#[cfg(feature = "std")]
pub(super) fn multiple_record(hour: u8) -> BACnetLogMultipleRecord {
    BACnetLogMultipleRecord {
        date: DATE,
        time: at(hour),
        log_data: LogData::Values(vec![
            LogValue::UnsignedValue(u64::from(hour)),
            LogValue::BooleanValue(hour.is_multiple_of(2)),
        ]),
    }
}

pub(super) fn reference(instance: u32) -> BACnetDeviceObjectPropertyReference {
    BACnetDeviceObjectPropertyReference {
        object_identifier: ObjectIdentifier::new(ObjectType::ANALOG_INPUT, instance).unwrap(),
        property_identifier: PropertyIdentifier::PRESENT_VALUE.to_raw(),
        property_array_index: None,
        device_identifier: None,
    }
}

// std: the file backend.
#[cfg(feature = "std")]
fn trend_snapshot(generation: u64) -> LogSnapshot<BACnetLogRecord> {
    LogSnapshot {
        object_identifier: ObjectIdentifier::new(ObjectType::TREND_LOG, 3).unwrap(),
        generation,
        buffer_size: 4,
        log_enable: true,
        stop_when_full: false,
        total_record_count: 7,
        records: (1..4).map(trend_record).collect(),
        last_notify_record: 5,
        records_since_notification_from: 6,
        notification_threshold: 4,
        start_time: (DATE, at(1)),
        stop_time: UNSPECIFIED_DATE_TIME,
        acquisition: Some(LogAcquisitionSettings {
            logging_type: LoggingType::POLLED,
            log_interval: 500,
            align_intervals: true,
            interval_offset: 20,
        }),
        log_device_object_property: vec![reference(1)],
        reporting: LogReportingSettings::default(),
    }
}

// std: the file backend.
#[cfg(feature = "std")]
fn event_snapshot(generation: u64) -> LogSnapshot<BACnetEventLogRecord> {
    LogSnapshot {
        object_identifier: ObjectIdentifier::new(ObjectType::EVENT_LOG, 3).unwrap(),
        generation,
        buffer_size: 4,
        log_enable: false,
        stop_when_full: true,
        total_record_count: 2,
        records: (1..3).map(event_record).collect(),
        last_notify_record: 0,
        records_since_notification_from: 0,
        notification_threshold: 0,
        start_time: UNSPECIFIED_DATE_TIME,
        stop_time: (DATE, at(23)),
        acquisition: None,
        log_device_object_property: Vec::new(),
        reporting: LogReportingSettings::default(),
    }
}

// std: the file backend.
#[cfg(feature = "std")]
fn multiple_snapshot(generation: u64) -> LogSnapshot<BACnetLogMultipleRecord> {
    LogSnapshot {
        object_identifier: ObjectIdentifier::new(ObjectType::TREND_LOG_MULTIPLE, 3).unwrap(),
        generation,
        buffer_size: 3,
        log_enable: true,
        stop_when_full: false,
        // Wrapped: the three records are 2^32 - 1, 1 and 2.
        total_record_count: 2,
        records: (1..4).map(multiple_record).collect(),
        last_notify_record: u32::MAX,
        records_since_notification_from: 1,
        notification_threshold: 0,
        start_time: UNSPECIFIED_DATE_TIME,
        stop_time: UNSPECIFIED_DATE_TIME,
        acquisition: Some(LogAcquisitionSettings {
            logging_type: LoggingType::TRIGGERED,
            log_interval: 0,
            align_intervals: false,
            interval_offset: 0,
        }),
        log_device_object_property: vec![reference(1), reference(2)],
        reporting: LogReportingSettings::default(),
    }
}

/// The log the snapshots above are of.
// std: the snapshots above.
#[cfg(feature = "std")]
fn trend_oid() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::TREND_LOG, 3).unwrap()
}

/// Files holding `slots`' images and no journal.
// std: the snapshots above.
#[cfg(feature = "std")]
fn files_holding(slots: [Option<Vec<u8>>; 2]) -> MemoryLogFiles {
    let files = MemoryLogFiles::new();
    let [first, second] = slots;
    files.set_slot(0, first);
    files.set_slot(1, second);
    files
}

// std: the snapshots above.
#[cfg(feature = "std")]
fn image(snapshot: &LogSnapshot<BACnetLogRecord>) -> Vec<u8> {
    codec::encode(snapshot).unwrap()
}

/// Flip one payload octet and fix nothing else, so the checksum fails.
// std: the snapshots above.
#[cfg(feature = "std")]
fn damage(mut data: Vec<u8>) -> Vec<u8> {
    data[30] ^= 0x55;
    data
}

// std: the snapshots above.
#[cfg(feature = "std")]
#[test]
fn each_family_round_trips_through_an_image() {
    fn round_trip<R: SnapshotRecord + std::fmt::Debug + PartialEq>(snapshot: LogSnapshot<R>) {
        let octets = codec::encode(&snapshot).unwrap();
        assert_eq!(octets[8..10], codec::SCHEMA_VERSION.to_be_bytes());
        assert_eq!(
            codec::decode::<R>(&octets, snapshot.object_identifier).unwrap(),
            snapshot
        );
    }
    round_trip(trend_snapshot(1));
    round_trip(event_snapshot(1));
    round_trip(multiple_snapshot(2));
}

// std: the snapshots above.
#[cfg(feature = "std")]
#[test]
fn a_damaged_newer_slot_falls_back_to_the_older_one() {
    let older = image(&trend_snapshot(1));
    let newer = image(&trend_snapshot(2));
    let files = files_holding([Some(damage(newer.clone())), Some(older.clone())]);
    let found = recovered::<BACnetLogRecord>(&files, trend_oid()).unwrap();
    assert_eq!(found.snapshot, Some(trend_snapshot(1)));
    assert_eq!(found.slot, Some(1));
    assert!(
        found.passed_over[0]
            .as_ref()
            .is_some_and(|error| error.is_damage())
    );
    // A truncated slot is damage too.
    let files = files_holding([Some(b"RBLOGS01".to_vec()), Some(older.clone())]);
    let found = recovered::<BACnetLogRecord>(&files, trend_oid()).unwrap();
    assert_eq!(found.snapshot, Some(trend_snapshot(1)));
    // With both damaged, and no journal that says a first open was under
    // way, there is nothing to load: refused, as 0.16 refuses it.
    let files = files_holding([Some(damage(newer)), Some(damage(older))]);
    let error = recovered::<BACnetLogRecord>(&files, trend_oid())
        .err()
        .unwrap();
    assert!(error.is_damage(), "{error:?}");
}

// std: the snapshots above.
#[cfg(feature = "std")]
#[test]
fn a_slot_that_decodes_but_does_not_hold_together_falls_back() {
    // Buffer_Size, the payload's first field, cut to 1 below the three
    // records it holds; the checksum is made to match.
    let mut data = image(&trend_snapshot(2));
    data[26..30].copy_from_slice(&1u32.to_be_bytes());
    reseal(&mut data);
    let files = files_holding([Some(data), Some(image(&trend_snapshot(1)))]);
    let found = recovered::<BACnetLogRecord>(&files, trend_oid()).unwrap();
    assert_eq!(found.snapshot, Some(trend_snapshot(1)));
}

/// Rewrite a slot's checksum after editing it, so only the edit is wrong.
// std: the snapshots above.
#[cfg(feature = "std")]
fn reseal(data: &mut [u8]) {
    let at = data.len() - 4;
    let checksum = crc32(&data[..at]);
    data[at..].copy_from_slice(&checksum.to_be_bytes());
}

// std: the snapshots above.
#[cfg(feature = "std")]
#[test]
fn another_objects_or_an_unknown_schemas_slot_is_refused_without_falling_back() {
    let mut other = trend_snapshot(2);
    other.object_identifier = ObjectIdentifier::new(ObjectType::TREND_LOG, 4).unwrap();
    let files = files_holding([
        Some(codec::encode(&other).unwrap()),
        Some(image(&trend_snapshot(1))),
    ]);
    let error = recovered::<BACnetLogRecord>(&files, trend_oid())
        .err()
        .unwrap();
    assert!(
        error.kind() == bacnet_types::error::PersistenceErrorKind::OtherObject
            && error.to_string().contains("another object"),
        "{error:?}"
    );

    let mut data = image(&trend_snapshot(2));
    data[8..10].copy_from_slice(&9u16.to_be_bytes());
    reseal(&mut data);
    let files = files_holding([Some(data), Some(image(&trend_snapshot(1)))]);
    let error = recovered::<BACnetLogRecord>(&files, trend_oid())
        .err()
        .unwrap();
    assert!(
        error.kind() == bacnet_types::error::PersistenceErrorKind::UnknownVersion(9)
            && error.to_string().contains("schema version 9"),
        "{error:?}"
    );
    // And a log does not open on such storage.
    let storage = Counted::on(&files);
    assert!(crate::trend::TrendLogObject::with_storage(3, "TL", 4, storage).is_err());
}

// std: the snapshots above.
#[cfg(feature = "std")]
#[test]
fn slots_disagreeing_at_one_generation_are_refused() {
    let mut twin = trend_snapshot(2);
    twin.log_enable = false;
    let files = files_holding([Some(image(&trend_snapshot(2))), Some(image(&twin))]);
    let error = recovered::<BACnetLogRecord>(&files, trend_oid())
        .err()
        .unwrap();
    assert!(
        error.is_damage() && error.to_string().contains("one generation"),
        "{error:?}"
    );
}

// std: the snapshots above.
#[cfg(feature = "std")]
#[test]
fn snapshots_that_do_not_hold_together_are_never_encoded() {
    let refused = |snapshot: &LogSnapshot<BACnetLogRecord>| {
        assert!(codec::encode(snapshot).is_err(), "{snapshot:?}");
    };
    let mut bad = trend_snapshot(0);
    refused(&bad);
    bad = trend_snapshot(1);
    bad.buffer_size = 2;
    refused(&bad);
    bad = trend_snapshot(1);
    bad.total_record_count = 0;
    refused(&bad);
    bad = trend_snapshot(1);
    bad.buffer_size = 3;
    bad.stop_when_full = true;
    refused(&bad);
    bad = trend_snapshot(1);
    bad.start_time.1.minute = Time::UNSPECIFIED;
    refused(&bad);
    bad = trend_snapshot(1);
    bad.acquisition = None;
    refused(&bad);
    bad = trend_snapshot(1);
    bad.log_device_object_property.push(reference(2));
    refused(&bad);
    bad = trend_snapshot(1);
    bad.acquisition.as_mut().unwrap().logging_type = LoggingType::TRIGGERED;
    refused(&bad);
    bad = trend_snapshot(1);
    bad.object_identifier = ObjectIdentifier::new(ObjectType::EVENT_LOG, 3).unwrap();
    refused(&bad);
    // A Trend Log Multiple never logs by COV, and an Event Log has no
    // acquisition settings.
    let mut multiple = multiple_snapshot(1);
    multiple.acquisition.as_mut().unwrap().logging_type = LoggingType::COV;
    assert!(codec::encode(&multiple).is_err());
    let mut event = event_snapshot(1);
    event.acquisition = trend_snapshot(1).acquisition;
    assert!(codec::encode(&event).is_err());
}

#[test]
fn the_default_cadence_is_one_hundred_records_or_a_minute() {
    let cadence = LogCommitCadence::default();
    assert_eq!(cadence.records, 100);
    assert_eq!(cadence.interval, std::time::Duration::from_secs(60));
}

// std: the snapshots above.
#[cfg(feature = "std")]
#[test]
fn a_crafted_record_count_is_refused_before_anything_is_reserved() {
    let snapshot = event_snapshot(1);
    let mut data = codec::encode(&snapshot).unwrap();
    // An Event Log's payload: 37 octets of fixed fields, the acquisition
    // presence octet, an empty reference list, then the record count.
    let at = super::codec::HEADER_LEN + 37 + 1 + 4;
    assert_eq!(data[at..at + 4], 2u32.to_be_bytes());
    // Past Buffer_Size (4), though the payload could still frame that
    // many length prefixes.
    data[at..at + 4].copy_from_slice(&5u32.to_be_bytes());
    reseal(&mut data);
    let error = codec::decode::<BACnetEventLogRecord>(&data, snapshot.object_identifier)
        .err()
        .unwrap();
    assert!(
        error.is_damage() && error.to_string().contains("count is too large"),
        "{error:?}"
    );
}

/// Storage that notes the thread each call after the open runs on.
// std: the writer has a thread of its own.
#[cfg(feature = "std")]
struct ThreadNoting(MemoryLogStorage, Mutex<Vec<std::thread::ThreadId>>);

// std: the writer has a thread of its own.
#[cfg(feature = "std")]
impl ThreadNoting {
    fn note(&self) {
        self.1.lock().unwrap().push(std::thread::current().id());
    }
}

// std: the writer has a thread of its own.
#[cfg(feature = "std")]
impl LogStorage for ThreadNoting {
    fn open(
        &self,
        blank_journal: &[u8; crate::snapshot::journal::TRANSACTIONS_OFFSET],
        limits: LogLimits,
    ) -> Result<LogOpened, Error> {
        self.0.open(blank_journal, limits)
    }
    fn read(&self, part: LogPart, offset: usize, buffer: &mut [u8]) -> Result<usize, Error> {
        self.0.read(part, offset, buffer)
    }
    fn append(&self, transactions: &[u8]) -> Result<(), Error> {
        self.note();
        self.0.append(transactions)
    }
    fn sync(&self) -> Result<(), Error> {
        self.note();
        self.0.sync()
    }
    fn cut_journal(&self, len: usize) -> Result<(), Error> {
        self.0.cut_journal(len)
    }
    fn begin_image(&self, spare: usize) -> Result<(), Error> {
        self.0.begin_image(spare)
    }
    fn write_image(&self, chunk: &[u8]) -> Result<(), Error> {
        self.0.write_image(chunk)
    }
    fn finish_image(&self) -> Result<(), Error> {
        self.0.finish_image()
    }
    fn abandon_image(&self) -> Result<(), Error> {
        self.0.abandon_image()
    }
    fn empty_journal(&self, mark: &[u8; crate::snapshot::journal::MARK_LEN]) -> Result<(), Error> {
        self.0.empty_journal(mark)
    }
    fn keep_damaged(&self, most: usize) -> Result<(), Error> {
        self.0.keep_damaged(most)
    }
    fn close(&self) {
        self.0.close();
    }
}

/// A log dropped with a record no sync has covered appends and
/// synchronizes on its writer thread: an application's storage is called
/// there, never on the dropping thread, which may be an async runtime's
/// (#2233).
// std: the writer has a thread of its own.
#[cfg(feature = "std")]
#[test]
fn a_dropped_logs_last_sync_runs_off_the_dropping_thread() {
    let storage = Arc::new(ThreadNoting(
        MemoryLogStorage::new(MemoryLogFiles::new()),
        Mutex::new(Vec::new()),
    ));
    let mut log = crate::trend::TrendLogObject::with_storage(1, "TL", 8, storage.clone()).unwrap();
    log.add_record(trend_record(1)).unwrap();
    drop(log);
    let threads = storage.1.lock().unwrap().clone();
    // The record's append, its sync, and the marker after the sync.
    assert_eq!(threads.len(), 3, "an append, a sync and the sync's marker");
    assert!(
        threads
            .iter()
            .all(|thread| *thread != std::thread::current().id())
    );
}
