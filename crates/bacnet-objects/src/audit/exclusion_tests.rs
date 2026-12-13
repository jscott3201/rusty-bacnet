//! The Audit Log and storage that says it keeps no second writer out
//! (#2921, maintainer decision 2026-12-12, "Backend declares its
//! exclusion"): refused unless the application allows it, whatever the
//! backend.

use std::sync::Arc;

use bacnet_types::error::Error;

use super::AuditLogObject;
use super::journal_tests::{INSTANCE, TempBase, clocked, numbers, record, refusal};
use crate::log_persistence::storage::without_os_locks;
use crate::log_persistence::tests::Counted;
use crate::log_persistence::{FileLogStorage, LockPolicy, LogStorage, WriterExclusion};

fn open(storage: Arc<dyn LogStorage>, lock: LockPolicy) -> Result<AuditLogObject, Error> {
    AuditLogObject::new(INSTANCE, "AL-1", 4, storage, lock).map(clocked)
}

/// A backend of the application's own that keeps nobody out is refused
/// under `Require`, having been read for nothing and closed, so its
/// files are free; under `WarnIfUnsupported` the same storage opens and
/// stores. A backend that locks, or that is the device's one writer,
/// opens under `Require`.
#[test]
fn a_backend_that_keeps_no_second_writer_out_is_refused_unless_allowed() {
    let storage = Counted::new();
    storage.declare(WriterExclusion::None);
    let refused = refusal(open(storage.clone(), LockPolicy::Require));
    assert!(refused.contains("keeps no second writer out"), "{refused}");
    assert_eq!(storage.closes(), 1, "the refused start closes its storage");
    assert!(!storage.files.is_locked());
    assert_eq!(storage.images(), 0, "nothing written");

    let mut allowed = open(storage.clone(), LockPolicy::WarnIfUnsupported).unwrap();
    assert_eq!(allowed.add_record(record(1, 0)).unwrap(), Some(1));
    drop(allowed);

    for exclusion in [WriterExclusion::SingleWriter, WriterExclusion::Locked] {
        let again = Counted::on(&storage.files);
        again.declare(exclusion);
        let mut log = open(again, LockPolicy::Require).expect("an excluding backend opens");
        assert_eq!(numbers(&log)[0], 1, "{exclusion:?}");
        log.add_record(record(2, 0)).unwrap();
    }
}

/// The policy is the log's: a file storage the application built to
/// open without locks is still refused by a log that requires one.
#[test]
fn a_file_storage_without_locks_is_refused_by_a_log_that_requires_one() {
    let base = TempBase::new("unlocked-by-hand");
    let storage = without_os_locks(|| {
        FileLogStorage::new(base.path(), LockPolicy::WarnIfUnsupported).unwrap()
    });
    let refused = refusal(open(Arc::new(storage), LockPolicy::Require));
    assert!(refused.contains("keeps no second writer out"), "{refused}");
}
