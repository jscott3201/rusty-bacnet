use crate::traits::Timed;
#[cfg(feature = "std")]
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(feature = "std")]
use std::sync::atomic::AtomicU64;
#[cfg(feature = "std")]
use std::sync::atomic::Ordering;

use bacnet_types::bitstring::LogStatus;
use bacnet_types::constructed::{
    BACnetAuditLogDatum, BACnetAuditLogRecord, BACnetAuditLogRecordResult, BACnetAuditNotification,
    BACnetRecipient,
};
use bacnet_types::enums::{AuditOperation, ErrorClass, ErrorCode, ObjectType, PropertyIdentifier};
use bacnet_types::error::{Error, RemoteError};
use bacnet_types::primitives::{Date, ObjectIdentifier, PropertyValue, Time};

use crate::clock::{ClockFrame, ClockReader};
use crate::traits::BACnetObject;

use super::test_support::{memory, seeded, storage, stored};
use super::{AuditLogObject, AuditLogSnapshot, AuditReporterObject, MAX_AUDIT_RECORDS};
use crate::log_persistence::tests::Counted;
use crate::log_persistence::{LockPolicy, MemoryLogFiles};

mod reporter;

// std: the file storage.
#[cfg(feature = "std")]
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

// std: the file storage.
#[cfg(feature = "std")]
fn temp_base(label: &str) -> PathBuf {
    let serial = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "rusty-bacnet-audit-{label}-{}-{serial}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("state")
}

// std: the file storage.
#[cfg(feature = "std")]
fn cleanup_base(base: &std::path::Path) {
    if let Some(parent) = base.parent() {
        let _ = std::fs::remove_dir_all(parent);
    }
}

fn rewrite_snapshot_checksum(data: &mut [u8]) {
    let checksum_start = data.len() - 4;
    let mut crc = !0u32;
    for byte in &data[..checksum_start] {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    data[checksum_start..].copy_from_slice(&(!crc).to_be_bytes());
}

fn oid(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::AUDIT_LOG, instance).unwrap()
}

fn timestamp(minute: u8) -> (Date, Time) {
    (
        Date {
            year: 124,
            month: 2,
            day: 29,
            day_of_week: 4,
        },
        Time {
            hour: 12,
            minute,
            second: 0,
            hundredths: 0,
        },
    )
}

fn record(minute: u8, datum: BACnetAuditLogDatum) -> BACnetAuditLogRecord {
    BACnetAuditLogRecord {
        timestamp: timestamp(minute),
        datum,
    }
}

#[derive(Clone)]
struct FixedClock(Option<ClockFrame>);

impl ClockReader for FixedClock {
    fn read_clock(&self) -> Option<ClockFrame> {
        self.0
    }
}

fn frame(minute: u8) -> ClockFrame {
    ClockFrame {
        local_date: timestamp(minute).0,
        local_time: timestamp(minute).1,
        utc_offset: 0,
        daylight_savings_status: false,
    }
}

fn assert_operational_problem(error: Error) {
    assert!(matches!(
        error,
        Error::Remote(RemoteError::Error { class, code })
            if class == ErrorClass::DEVICE
                && code == ErrorCode::OPERATIONAL_PROBLEM
    ));
}

/// What `log` serves, as a snapshot without its generation, which only
/// an image's write moves.
fn served(log: &AuditLogObject) -> (u32, bool, u64, Vec<BACnetAuditLogRecordResult>) {
    (
        log.buffer_size(),
        log.log_enable(),
        log.total_record_count(),
        log.records().iter().cloned().collect(),
    )
}

/// `snapshot` as [`served`] gives it.
fn held(snapshot: &AuditLogSnapshot) -> (u32, bool, u64, Vec<BACnetAuditLogRecordResult>) {
    (
        snapshot.capacity,
        snapshot.log_enable,
        snapshot.total_record_count,
        snapshot.records.clone(),
    )
}

/// What a start would serve from `files` for Audit Log `instance`.
fn stored_in(files: &MemoryLogFiles, instance: u32) -> AuditLogSnapshot {
    stored(files, oid(instance))
        .expect("files a start takes")
        .expect("an image")
}

/// The files' octets as they stand.
/// What each of the files holds; opening makes a missing file, with
/// nothing in it, so the two read the same.
fn octets(files: &MemoryLogFiles) -> [Vec<u8>; 3] {
    [files.slot(0), files.slot(1), files.journal()].map(Option::unwrap_or_default)
}

/// A new log as configured, or with this state.
fn snapshot(
    instance: u32,
    capacity: u32,
    total: u64,
    records: &[(u64, BACnetAuditLogRecord)],
) -> AuditLogSnapshot {
    AuditLogSnapshot {
        object_identifier: oid(instance),
        generation: 1,
        capacity,
        log_enable: true,
        total_record_count: total,
        records: records
            .iter()
            .map(|(sequence_number, record)| BACnetAuditLogRecordResult {
                sequence_number: *sequence_number,
                record: record.clone(),
            })
            .collect(),
        completed_receipts: Vec::new(),
        description: None,
    }
}

fn notification(
    target_priority: Option<u8>,
    target_value: Option<Vec<u8>>,
) -> BACnetAuditNotification {
    let device = ObjectIdentifier::new(ObjectType::DEVICE, 1).unwrap();
    BACnetAuditNotification {
        source_timestamp: None,
        target_timestamp: None,
        source_device: BACnetRecipient::Device(device),
        source_object: None,
        operation: AuditOperation::GENERAL,
        source_comment: None,
        target_comment: None,
        invoke_id: None,
        source_user_id: None,
        source_user_role: None,
        target_device: BACnetRecipient::Device(device),
        target_object: None,
        target_property: None,
        target_priority,
        target_value,
        current_value: None,
        result: None,
    }
}

/// Records the log refuses: a time of 24 hours, a month of 20, a priority
/// of 0 and a value past the record cap.
fn invalid_records() -> Vec<BACnetAuditLogRecord> {
    let mut invalid_timestamp = record(1, BACnetAuditLogDatum::LogStatus(LogStatus::empty()));
    invalid_timestamp.timestamp.1.hour = 24;
    let mut invalid_date = record(1, BACnetAuditLogDatum::LogStatus(LogStatus::empty()));
    invalid_date.timestamp.0.month = 20;
    vec![
        invalid_timestamp,
        invalid_date,
        record(
            1,
            BACnetAuditLogDatum::AuditNotification(notification(Some(0), None)),
        ),
        record(
            1,
            BACnetAuditLogDatum::AuditNotification(notification(
                None,
                Some(vec![0; 1024 * 1024 + 1]),
            )),
        ),
    ]
}

// std: the file storage.
#[cfg(feature = "std")]
#[test]
fn audit_restart_restores_exact_typed_state() {
    let base = temp_base("restart");
    let mut log = AuditLogObject::with_file(
        1,
        "AL-1",
        3,
        &base,
        crate::log_persistence::LockPolicy::Require,
    )
    .unwrap();
    assert_eq!(
        log.add_record(record(1, BACnetAuditLogDatum::TimeChange(1.5)))
            .unwrap(),
        Some(1)
    );
    assert_eq!(
        log.add_record(record(
            2,
            BACnetAuditLogDatum::LogStatus(LogStatus::empty())
        ))
        .unwrap(),
        Some(2)
    );
    let expected = log.records().clone();
    drop(log);

    let reopened = AuditLogObject::with_file(
        1,
        "AL-1",
        3,
        &base,
        crate::log_persistence::LockPolicy::Require,
    )
    .unwrap();
    assert_eq!(reopened.records(), &expected);
    assert_eq!(reopened.buffer_size(), 3);
    assert!(reopened.log_enable());
    assert_eq!(reopened.total_record_count(), 2);
    drop(reopened);
    cleanup_base(&base);
}

#[test]
fn audit_capacity_eviction_and_total_wrap_are_transactional() {
    let mut seed = snapshot(
        1,
        2,
        u64::MAX,
        &[(
            u64::MAX,
            record(0, BACnetAuditLogDatum::LogStatus(LogStatus::empty())),
        )],
    );
    seed.generation = 7;
    let files = seeded(&seed);
    let mut log = AuditLogObject::new(1, "AL-1", 2, storage(&files), LockPolicy::Require).unwrap();
    assert_eq!(
        log.add_record(record(1, BACnetAuditLogDatum::TimeChange(2.0)))
            .unwrap(),
        Some(1)
    );
    assert_eq!(
        log.add_record(record(2, BACnetAuditLogDatum::TimeChange(3.0)))
            .unwrap(),
        Some(2)
    );
    assert_eq!(log.total_record_count(), 2);
    assert_eq!(
        log.records()
            .iter()
            .map(|entry| entry.sequence_number)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(held(&stored_in(&files, 1)), served(&log));
}

#[test]
fn zero_capacity_counts_then_discards_ordinary_and_status_records() {
    let mut log = AuditLogObject::new(1, "AL-1", 0, memory(), LockPolicy::Require).unwrap();
    log.bind_clocks(&crate::traits::Clocks {
        clock: Some(Arc::new(FixedClock(Some(frame(1))))),
        ..crate::traits::Clocks::default()
    });

    assert_eq!(
        log.add_record(record(0, BACnetAuditLogDatum::TimeChange(1.0)))
            .unwrap(),
        Some(1)
    );
    assert!(log.records().is_empty());
    assert_eq!(log.purge().unwrap(), 2);
    assert!(log.records().is_empty());
    assert_eq!(log.total_record_count(), 2);
}

#[test]
fn zero_capacity_validates_enabled_records_before_advancing_sequence() {
    let files = MemoryLogFiles::new();
    let mut log = AuditLogObject::new(1, "AL-1", 0, storage(&files), LockPolicy::Require).unwrap();
    let before = served(&log);
    let on_storage = octets(&files);

    for invalid_record in invalid_records() {
        assert!(log.add_record(invalid_record).is_err());
        assert_eq!(served(&log), before);
        assert_eq!(octets(&files), on_storage);
    }

    let mut off = snapshot(2, 0, 0, &[]);
    off.log_enable = false;
    let disabled = seeded(&off);
    let mut disabled_log =
        AuditLogObject::new(2, "AL-2", 0, storage(&disabled), LockPolicy::Require).unwrap();
    let disabled_before = served(&disabled_log);
    let on_storage = octets(&disabled);
    let mut ignored = record(1, BACnetAuditLogDatum::LogStatus(LogStatus::empty()));
    ignored.timestamp.0.month = 20;
    assert_eq!(disabled_log.add_record(ignored).unwrap(), None);
    assert_eq!(served(&disabled_log), disabled_before);
    assert_eq!(octets(&disabled), on_storage);
}

#[test]
fn an_image_no_slot_holds_whole_is_damage_and_its_numbers_stay_spent() {
    let running = MemoryLogFiles::new();
    let mut log =
        AuditLogObject::new(1, "AL-1", 4, storage(&running), LockPolicy::Require).unwrap();
    log.add_record(record(1, BACnetAuditLogDatum::TimeChange(1.0)))
        .unwrap();
    // The files as a power loss leaves them, the record in the journal.
    let files = running.detached();
    drop(log);

    // Damage every image. The journal's records build on one, so the
    // start reports damage: it keeps a copy of the journal and starts
    // empty, with the count past every number the journal gave out.
    for slot in 0..2 {
        if files.slot(slot).is_some() {
            files.set_slot(slot, Some(b"damaged-slot".to_vec()));
        }
    }
    let journal = files.journal().expect("a journal");
    let mut log = AuditLogObject::new(1, "AL-1", 4, storage(&files), LockPolicy::Require).unwrap();
    assert!(log.records().is_empty());
    assert!(log.total_record_count() >= 1);
    assert!(files.damaged().iter().any(|(_, copy)| *copy == journal));
    let next = log
        .add_record(record(1, BACnetAuditLogDatum::TimeChange(2.0)))
        .unwrap()
        .expect("a record");
    assert!(next >= 2, "number {next} was given out again");
}

#[test]
fn a_whole_image_of_another_version_or_object_refuses_the_start() {
    let original = crate::snapshot::audit_log::encode(&snapshot(1, 2, 0, &[])).unwrap();
    let mut unknown_version = original.clone();
    unknown_version[8..10].copy_from_slice(&6u16.to_be_bytes());
    rewrite_snapshot_checksum(&mut unknown_version);
    let mut wrong_identity = original.clone();
    wrong_identity[10..14].copy_from_slice(&oid(2).encode());
    rewrite_snapshot_checksum(&mut wrong_identity);
    for image in [
        unknown_version,
        wrong_identity,
        original[..original.len() - 1].to_vec(),
    ] {
        let files = MemoryLogFiles::new();
        files.set_slot(1, Some(image));
        let found = octets(&files);
        assert!(AuditLogObject::new(1, "AL-1", 2, storage(&files), LockPolicy::Require).is_err());
        assert_eq!(octets(&files), found);
    }
}

#[test]
fn identity_capacity_and_sequence_validation_fail_closed() {
    assert!(
        AuditLogObject::new(
            1,
            "AL-1",
            MAX_AUDIT_RECORDS + 1,
            memory(),
            LockPolicy::Require
        )
        .is_err()
    );
    assert!(
        AuditLogObject::new(2, "AL-2", MAX_AUDIT_RECORDS, memory(), LockPolicy::Require).is_ok()
    );
    let zero_sequence = snapshot(
        2,
        2,
        1,
        &[
            (
                0,
                record(0, BACnetAuditLogDatum::LogStatus(LogStatus::empty())),
            ),
            (
                1,
                record(1, BACnetAuditLogDatum::LogStatus(LogStatus::empty())),
            ),
        ],
    );
    if let Ok(image) = crate::snapshot::audit_log::encode(&zero_sequence) {
        let files = MemoryLogFiles::new();
        files.set_slot(1, Some(image));
        assert!(AuditLogObject::new(2, "AL-2", 2, storage(&files), LockPolicy::Require).is_err());
    }
}

// std: the file storage.
#[cfg(feature = "std")]
#[test]
fn an_empty_base_path_is_refused() {
    assert!(
        AuditLogObject::with_file(
            1,
            "AL-1",
            1,
            "",
            crate::log_persistence::LockPolicy::Require
        )
        .is_err()
    );
}

#[test]
fn oversized_record_is_rejected_before_durable_or_memory_mutation() {
    let files = MemoryLogFiles::new();
    let mut log = AuditLogObject::new(1, "AL-1", 1, storage(&files), LockPolicy::Require).unwrap();
    let on_storage = octets(&files);
    let oversized = record(
        1,
        BACnetAuditLogDatum::AuditNotification(notification(None, Some(vec![0; 1024 * 1024 + 1]))),
    );
    assert!(log.add_record(oversized).is_err());
    assert!(log.records().is_empty());
    assert_eq!(log.total_record_count(), 0);
    assert_eq!(octets(&files), on_storage);
    drop(log);

    let reopened = AuditLogObject::new(1, "AL-1", 1, storage(&files), LockPolicy::Require).unwrap();
    assert!(reopened.records().is_empty());
    assert_eq!(reopened.total_record_count(), 0);
}

#[test]
fn a_stored_image_past_its_capacity_is_refused_when_read() {
    // The codec writes no image the log would refuse (its own tests
    // check each refusal); one patched on storage to hold more records
    // than its Buffer_Size is refused by the start.
    let two = snapshot(
        1,
        2,
        2,
        &[
            (
                1,
                record(1, BACnetAuditLogDatum::LogStatus(LogStatus::empty())),
            ),
            (
                2,
                record(2, BACnetAuditLogDatum::LogStatus(LogStatus::empty())),
            ),
        ],
    );
    let mut image = crate::snapshot::audit_log::encode(&two).unwrap();
    // Magic, version, object and generation, then the payload's length.
    image[26..30].copy_from_slice(&1u32.to_be_bytes());
    rewrite_snapshot_checksum(&mut image);
    let files = MemoryLogFiles::new();
    files.set_slot(1, Some(image));
    assert!(AuditLogObject::new(1, "AL-1", 1, storage(&files), LockPolicy::Require).is_err());
    assert!(AuditLogObject::new(1, "AL-1", 2, storage(&files), LockPolicy::Require).is_err());
}

#[test]
fn write_and_sync_failures_preserve_memory_and_prior_storage() {
    // The job's append is its first step and its sync the second.
    for failing_step in [0, 1] {
        let files = MemoryLogFiles::new();
        let counted = Counted::on(&files);
        let mut log =
            AuditLogObject::new(1, "AL-1", 2, counted.clone(), LockPolicy::Require).unwrap();
        let before = stored_in(&files, 1);
        let faults = counted.faults();
        faults.fail_at(faults.steps() + failing_step);

        assert!(
            log.add_record(record(1, BACnetAuditLogDatum::TimeChange(1.0)))
                .is_err()
        );
        assert!(log.records().is_empty());
        // The failed change's number is spent: the next record takes the
        // one after it.
        assert_eq!(log.total_record_count(), 1);
        log.wait_for_commits();
        let after = stored_in(&files, 1);
        assert_eq!(after.records, before.records);
        assert_eq!(held(&after), served(&log));
        assert_eq!(
            log.add_record(record(2, BACnetAuditLogDatum::TimeChange(2.0)))
                .unwrap(),
            Some(2)
        );
    }
}

#[test]
fn log_enable_commit_failure_preserves_storage_and_retries() {
    let files = MemoryLogFiles::new();
    let counted = Counted::on(&files);
    let mut log = AuditLogObject::new(1, "AL-1", 4, counted.clone(), LockPolicy::Require).unwrap();
    log.add_record(record(1, BACnetAuditLogDatum::TimeChange(1.0)))
        .unwrap();
    log.bind_clocks(&crate::traits::Clocks {
        clock: Some(Arc::new(FixedClock(Some(frame(2))))),
        ..crate::traits::Clocks::default()
    });
    let before = served(&log);
    log.write_property(
        PropertyIdentifier::ENABLE,
        None,
        PropertyValue::Boolean(true),
        None,
    )
    .unwrap();
    assert_eq!(served(&log), before);
    assert!(
        log.write_property(
            PropertyIdentifier::ENABLE,
            None,
            PropertyValue::Unsigned(0),
            None
        )
        .is_err()
    );
    assert_eq!(served(&log), before);
    let faults = counted.faults();
    faults.fail_at(faults.steps() + 1);
    assert!(
        log.write_property(
            PropertyIdentifier::ENABLE,
            None,
            PropertyValue::Boolean(false),
            None
        )
        .is_err()
    );
    // Only the status record's number is spent.
    assert_eq!(served(&log).3, before.3);
    assert!(log.log_enable());
    log.wait_for_commits();
    assert_eq!(held(&stored_in(&files, 1)), served(&log));
    log.write_property(
        PropertyIdentifier::ENABLE,
        None,
        PropertyValue::Boolean(false),
        None,
    )
    .unwrap();
    assert_eq!(held(&stored_in(&files, 1)), served(&log));
    assert_eq!(
        log.read_property(PropertyIdentifier::ENABLE, None).unwrap(),
        PropertyValue::Boolean(false)
    );
    assert_eq!(log.records().len(), 2);
    assert_eq!(log.records().back().unwrap().sequence_number, 3);
}

#[test]
fn clocked_enable_and_purge_statuses_persist_and_record_count_is_read_only() {
    let files = MemoryLogFiles::new();
    let mut log = AuditLogObject::new(1, "AL-1", 4, storage(&files), LockPolicy::Require).unwrap();
    let before = served(&log);
    let on_storage = octets(&files);

    let error = log
        .write_property(
            PropertyIdentifier::ENABLE,
            None,
            PropertyValue::Boolean(false),
            None,
        )
        .unwrap_err();
    assert_operational_problem(error);
    assert_eq!(served(&log), before);
    assert_eq!(octets(&files), on_storage);
    assert_operational_problem(log.purge().unwrap_err());
    assert_eq!(served(&log), before);
    assert_eq!(octets(&files), on_storage);

    let mut invalid = frame(1);
    invalid.local_time.hour = 24;
    log.bind_clocks(&crate::traits::Clocks {
        clock: Some(Arc::new(FixedClock(Some(invalid)))),
        ..crate::traits::Clocks::default()
    });
    let error = log
        .write_property(
            PropertyIdentifier::ENABLE,
            None,
            PropertyValue::Boolean(false),
            None,
        )
        .unwrap_err();
    assert_operational_problem(error);
    assert_eq!(served(&log), before);
    assert_eq!(octets(&files), on_storage);
    assert_operational_problem(log.purge().unwrap_err());
    assert_eq!(served(&log), before);
    assert_eq!(octets(&files), on_storage);

    log.bind_clocks(&crate::traits::Clocks {
        clock: Some(Arc::new(FixedClock(Some(frame(2))))),
        ..crate::traits::Clocks::default()
    });
    log.write_property(
        PropertyIdentifier::ENABLE,
        None,
        PropertyValue::Boolean(false),
        None,
    )
    .unwrap();
    assert!(!log.log_enable());
    assert!(matches!(
        log.records().back().unwrap().record.datum,
        BACnetAuditLogDatum::LogStatus(LogStatus::LOG_DISABLED)
    ));

    assert_eq!(log.purge().unwrap(), 2);
    assert_eq!(log.records().len(), 1);
    // Logging is off, so the purge record carries LOG_DISABLED too.
    assert_eq!(
        log.records().back().unwrap().record.datum,
        BACnetAuditLogDatum::LogStatus(LogStatus::BUFFER_PURGED | LogStatus::LOG_DISABLED)
    );

    let stored = stored_in(&files, 1);
    assert!(!stored.log_enable);
    assert_eq!(held(&stored), served(&log));

    let count_before = log.records().len();
    assert!(
        log.write_property(
            PropertyIdentifier::RECORD_COUNT,
            None,
            PropertyValue::Unsigned(0),
            None,
        )
        .is_err()
    );
    assert_eq!(log.records().len(), count_before);
}

#[test]
fn audit_log_read_object_type_and_reporter_behavior_remain_available() {
    let log = AuditLogObject::new(1, "AL-1", 100, memory(), LockPolicy::Require).unwrap();
    assert_eq!(
        log.read_property(PropertyIdentifier::OBJECT_TYPE, None)
            .unwrap(),
        PropertyValue::Enumerated(ObjectType::AUDIT_LOG.to_raw())
    );

    let reporter = AuditReporterObject::new(1, "AR-1").unwrap();
    assert_eq!(
        reporter
            .read_property(PropertyIdentifier::OBJECT_TYPE, None)
            .unwrap(),
        PropertyValue::Enumerated(ObjectType::AUDIT_REPORTER.to_raw())
    );
}
