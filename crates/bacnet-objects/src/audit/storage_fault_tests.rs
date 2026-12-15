//! While storage fails an Audit Log (#2921 part B, items 3 and 4): what
//! a reader sees (Reliability UNRELIABLE_OTHER, with Status_Flags' FAULT
//! following it, until the cause clears), and a damaged journal whose
//! copy cannot be kept, which the log serves from and retries.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_types::enums::{PropertyIdentifier, Reliability};
use bacnet_types::primitives::PropertyValue;

use super::held_tests::refusing;
use super::journal_tests::{INSTANCE, Images, clocked, notification, record, served};
use super::test_support::storage;
use super::{AuditBatchStage, AuditLogObject};
use crate::log_persistence::{LockPolicy, MemoryLogFiles};
use crate::traits::{BACnetObject, Timed};

/// Reliability and whether Status_Flags' FAULT is set.
pub(super) fn fault(log: &AuditLogObject) -> (Reliability, bool) {
    let PropertyValue::Enumerated(reliability) = log
        .read_property(PropertyIdentifier::RELIABILITY, None)
        .unwrap()
    else {
        panic!("Reliability is an enumeration");
    };
    let PropertyValue::BitString { data, .. } = log
        .read_property(PropertyIdentifier::STATUS_FLAGS, None)
        .unwrap()
    else {
        panic!("Status_Flags is a bit string");
    };
    (Reliability::from_raw(reliability), data[0] & 0x40 != 0)
}

/// Storage failed: UNRELIABLE_OTHER with FAULT set while the log refuses
/// records, and while an image from memory is queued or being written,
/// both cleared once the image lands.
#[test]
fn a_failed_storage_is_a_fault_until_its_image_lands() {
    let files = MemoryLogFiles::new();
    let (mut log, images, _) = refusing(&files);
    assert_eq!(fault(&log), (Reliability::UNRELIABLE_OTHER, true));
    // An image that fails keeps the fault.
    log.advance_monotonic_time(Duration::from_secs(100));
    log.wait_for_commits();
    assert_eq!(fault(&log), (Reliability::UNRELIABLE_OTHER, true));
    images.fail.store(false, Ordering::SeqCst);
    // The pass at 200 starts the doubled wait, and the one at 300 writes
    // the image: the fault stands while it is written.
    log.advance_monotonic_time(Duration::from_secs(200));
    log.wait_for_commits();
    let (reached, go) = images.hold();
    log.advance_monotonic_time(Duration::from_secs(300));
    reached
        .recv_timeout(Duration::from_secs(10))
        .expect("the image was begun");
    assert_eq!(fault(&log), (Reliability::UNRELIABLE_OTHER, true));
    go.send(()).unwrap();
    log.wait_for_commits();
    assert!(!log.store.refusing());
    assert_eq!(fault(&log), (Reliability::NO_FAULT_DETECTED, false));
}

/// Files whose journal is damaged: a byte of its last record's comment.
fn damaged_journal() -> (MemoryLogFiles, Vec<u8>) {
    let files = MemoryLogFiles::new();
    let mut log = clocked(
        AuditLogObject::new(INSTANCE, "AL-1", 200, storage(&files), LockPolicy::Require).unwrap(),
    );
    log.add_record(record(1, 1_000)).unwrap();
    log.add_record(record(2, 1_000)).unwrap();
    drop(log);
    let mut journal = files.journal().unwrap();
    let at = journal
        .windows(16)
        .rposition(|run| run.iter().all(|octet| *octet == b'x'))
        .unwrap();
    journal[at] ^= 0x55;
    files.set_journal(Some(journal.clone()));
    (files, journal)
}

/// A log on `files` whose damaged journal's copy fails while
/// `images.fail_copies` is set.
fn owing(files: &MemoryLogFiles) -> (AuditLogObject, Arc<Images>) {
    let images = Images::on(files);
    images.fail_copies.store(true, Ordering::SeqCst);
    let log = clocked(
        AuditLogObject::new(INSTANCE, "AL-1", 200, images.clone(), LockPolicy::Require).unwrap(),
    );
    (log, images)
}

/// A damaged journal whose copy cannot be kept: the log opens, serves
/// what it loaded, reports the fault, refuses records and holds a peer's
/// unconfirmed ones, with the files as found and locked. Once the copy
/// can be kept, a pass keeps it and writes the image, the fault clears,
/// what was held is stored, and a restart serves the log.
#[test]
fn a_damaged_journal_whose_copy_cannot_be_kept_is_served_and_retried() {
    let (files, journal) = damaged_journal();
    let (mut log, images) = owing(&files);
    let loaded = served(&log);
    assert_eq!(fault(&log), (Reliability::UNRELIABLE_OTHER, true));
    assert!(log.add_record(record(3, 0)).is_err());
    let stage = log
        .stage_notification_batch(&[notification(4, 0)], 2_000, None)
        .unwrap();
    assert!(matches!(stage, AuditBatchStage::Held), "{stage:?}");
    log.wait_for_commits();
    assert_eq!(served(&log).records, loaded.records);
    assert_eq!(files.journal(), Some(journal), "the files as found");
    assert!(files.damaged().is_empty());
    assert!(files.is_locked());
    assert_eq!(fault(&log), (Reliability::UNRELIABLE_OTHER, true));
    // While a try runs the fault stands, and a peer's notification is
    // still held.
    let (reached, go) = images.hold();
    log.advance_monotonic_time(Duration::from_secs(10));
    log.advance_monotonic_time(Duration::from_secs(20));
    reached
        .recv_timeout(Duration::from_secs(10))
        .expect("the copy was tried");
    assert_eq!(fault(&log), (Reliability::UNRELIABLE_OTHER, true));
    let stage = log
        .stage_notification_batch(&[notification(6, 0)], 2_000, None)
        .unwrap();
    assert!(matches!(stage, AuditBatchStage::Held), "{stage:?}");
    go.send(()).unwrap();
    log.wait_for_commits();

    images.fail_copies.store(false, Ordering::SeqCst);
    for second in [100, 200, 300, 400] {
        log.advance_monotonic_time(Duration::from_secs(second));
        log.wait_for_commits();
    }
    assert_eq!(fault(&log), (Reliability::NO_FAULT_DETECTED, false));
    assert_eq!(files.damaged().len(), 1, "the copy is kept");
    assert_eq!(log.held_notifications(), 0, "what was held is stored");
    log.add_record(record(5, 0)).unwrap();
    let ended = served(&log);
    assert_eq!(ended.records.len(), loaded.records.len() + 3);
    drop(log);
    let restarted =
        AuditLogObject::new(INSTANCE, "AL-1", 200, storage(&files), LockPolicy::Require).unwrap();
    assert_eq!(served(&restarted), ended);
}

/// The copy is tried again on the backoff of an image after a failure:
/// at the first pass, then after waits that double from a second, each
/// counted from the pass after a try, until they stand at a minute.
#[test]
fn a_copy_owed_is_retried_on_a_doubling_backoff_capped_at_a_minute() {
    let (files, _) = damaged_journal();
    let (mut log, images) = owing(&files);
    let mut tries = Vec::new();
    for second in 0..=200 {
        let before = images.copies.load(Ordering::SeqCst);
        log.advance_monotonic_time(Duration::from_secs(second));
        log.wait_for_commits();
        if images.copies.load(Ordering::SeqCst) > before {
            tries.push(second);
        }
    }
    assert_eq!(tries, [0, 2, 5, 10, 19, 36, 69, 130, 191]);
    assert_eq!(fault(&log), (Reliability::UNRELIABLE_OTHER, true));
}

/// A peer's notification that comes while the writer tries the copy
/// keeps the backoff: the next try waits its doubled second.
#[test]
fn a_notification_during_a_copy_try_keeps_the_backoff() {
    let (files, _) = damaged_journal();
    let (mut log, images) = owing(&files);
    let (reached, go) = images.hold();
    log.advance_monotonic_time(Duration::from_secs(0));
    reached
        .recv_timeout(Duration::from_secs(10))
        .expect("the copy was tried");
    let stage = log
        .stage_notification_batch(&[notification(4, 0)], 2_000, None)
        .unwrap();
    assert!(matches!(stage, AuditBatchStage::Held), "{stage:?}");
    go.send(()).unwrap();
    log.wait_for_commits();
    let tried = images.copies.load(Ordering::SeqCst);
    log.advance_monotonic_time(Duration::from_secs(1));
    log.wait_for_commits();
    assert_eq!(images.copies.load(Ordering::SeqCst), tried, "not due yet");
    log.advance_monotonic_time(Duration::from_secs(2));
    log.wait_for_commits();
    assert_eq!(images.copies.load(Ordering::SeqCst), tried + 1);
}

/// The copy is kept, but the image after it fails (#3088): the storage
/// stays open under its lock, so a second writer is refused, and the log
/// refuses records with the fault. The next image from memory, on the
/// backoff, writes the log whole and clears the fault, with no second
/// copy and no restart; a restart then serves what the log served.
#[test]
fn an_image_that_fails_after_the_copy_keeps_the_lock_and_is_written_again() {
    let (files, _) = damaged_journal();
    let (mut log, images) = owing(&files);
    let loaded = served(&log);
    images.fail_copies.store(false, Ordering::SeqCst);
    images.fail.store(true, Ordering::SeqCst);
    for second in [0, 100, 200] {
        log.advance_monotonic_time(Duration::from_secs(second));
        log.wait_for_commits();
    }
    assert_eq!(files.damaged().len(), 1, "the copy is kept");
    assert!(files.is_locked(), "the storage stays locked");
    assert!(
        AuditLogObject::new(INSTANCE, "AL-2", 200, storage(&files), LockPolicy::Require).is_err(),
        "a second writer is refused"
    );
    assert_eq!(fault(&log), (Reliability::UNRELIABLE_OTHER, true));
    assert!(log.add_record(record(3, 0)).is_err());
    let stage = log
        .stage_notification_batch(&[notification(4, 0)], 2_000, None)
        .unwrap();
    assert!(matches!(stage, AuditBatchStage::Held), "{stage:?}");

    images.fail.store(false, Ordering::SeqCst);
    for second in [300, 400, 500, 600] {
        log.advance_monotonic_time(Duration::from_secs(second));
        log.wait_for_commits();
    }
    assert_eq!(fault(&log), (Reliability::NO_FAULT_DETECTED, false));
    assert_eq!(files.damaged().len(), 1, "no second copy");
    assert_eq!(log.held_notifications(), 0, "what was held is stored");
    log.add_record(record(5, 0)).unwrap();
    let ended = served(&log);
    assert_eq!(ended.records.len(), loaded.records.len() + 2);
    drop(log);
    let restarted =
        AuditLogObject::new(INSTANCE, "AL-1", 200, storage(&files), LockPolicy::Require).unwrap();
    assert_eq!(fault(&restarted), (Reliability::NO_FAULT_DETECTED, false));
    assert_eq!(served(&restarted), ended);
}

/// A log let go of while it still owes the copy wrote nothing: its
/// release succeeds and frees the files, which the next start finds as
/// they were and tries again.
#[test]
fn a_log_that_owes_its_copy_lets_go_of_the_files_as_found() {
    let (files, journal) = damaged_journal();
    let (mut log, _images) = owing(&files);
    let release = crate::durable::DurableWrites::release_storage(&mut log).unwrap();
    release.finish().unwrap();
    assert!(!files.is_locked());
    assert_eq!(files.journal(), Some(journal));
    drop(log);
    let (again, _) = owing(&files);
    assert_eq!(fault(&again), (Reliability::UNRELIABLE_OTHER, true));
}

/// A copy past the highest number spends the numbers: the log owes its
/// copy, with the fault, until the operator takes that copy away; the
/// next try then keeps the copy under the first number.
#[test]
fn spent_copy_numbers_are_a_fault_until_the_highest_copy_is_taken_away() {
    let (files, journal) = damaged_journal();
    files.set_damaged(u32::MAX, Some(vec![9]));
    let mut log = clocked(
        AuditLogObject::new(INSTANCE, "AL-1", 200, storage(&files), LockPolicy::Require).unwrap(),
    );
    for second in [0, 100, 200] {
        log.advance_monotonic_time(Duration::from_secs(second));
        log.wait_for_commits();
    }
    assert_eq!(fault(&log), (Reliability::UNRELIABLE_OTHER, true));
    assert!(log.add_record(record(3, 0)).is_err());
    assert_eq!(files.damaged(), [(u32::MAX, vec![9])]);

    files.set_damaged(u32::MAX, None);
    for second in [300, 400, 500] {
        log.advance_monotonic_time(Duration::from_secs(second));
        log.wait_for_commits();
    }
    assert_eq!(fault(&log), (Reliability::NO_FAULT_DETECTED, false));
    assert_eq!(files.damaged(), [(1, journal)]);
    log.add_record(record(4, 0)).unwrap();
}

/// An image the log queues while a try of the copy runs is not lost to
/// the try's failure: the writer leaves the log taking changes behind it,
/// and finishes the start with it next. That image holds numbers the one
/// the failed try took did not.
#[test]
fn an_image_queued_during_a_failing_copy_try_is_the_next_try() {
    let (files, _) = damaged_journal();
    let (mut log, images) = owing(&files);
    let (reached, go) = images.hold();
    log.advance_monotonic_time(Duration::from_secs(0));
    reached
        .recv_timeout(Duration::from_secs(10))
        .expect("the first try");
    let newer = log.current_snapshot();
    log.store.resync(newer);
    let (again, go_again) = images.hold();
    go.send(()).unwrap();
    again
        .recv_timeout(Duration::from_secs(10))
        .expect("the queued image's try");
    assert!(
        !log.store.refusing(),
        "the queued image answers the failed try"
    );
    images.fail_copies.store(false, Ordering::SeqCst);
    go_again.send(()).unwrap();
    log.wait_for_commits();
    // The start's own try, the pass's, and the queued image's.
    assert_eq!(images.copies.load(Ordering::SeqCst), 3);
    assert_eq!(fault(&log), (Reliability::NO_FAULT_DETECTED, false));
    log.add_record(record(3, 0)).unwrap();
}

/// A pass that falls inside the write of an image that then fails keeps
/// the backoff: the next try waits its doubled second, and is not made
/// at once. (The writer's `set_late` waits before it takes the queue,
/// while the image is still queued; the hold here waits inside the
/// write, after the take, which is the window.)
#[test]
fn a_pass_during_a_failing_image_keeps_the_backoff() {
    let files = MemoryLogFiles::new();
    let (mut log, images, _) = refusing(&files);
    let failed = || images.failed.load(Ordering::SeqCst);
    let (reached, go) = images.hold();
    // The first pass writes the image at once.
    log.advance_monotonic_time(Duration::from_secs(100));
    reached
        .recv_timeout(Duration::from_secs(10))
        .expect("the image was begun");
    log.advance_monotonic_time(Duration::from_secs(150));
    go.send(()).unwrap();
    log.wait_for_commits();
    let tried = failed();
    // The pass at 200 starts the wait of a second; the one at 300 tries.
    log.advance_monotonic_time(Duration::from_secs(200));
    log.wait_for_commits();
    assert_eq!(failed(), tried, "not due yet");
    log.advance_monotonic_time(Duration::from_secs(300));
    log.wait_for_commits();
    assert_eq!(failed(), tried + 1);
}
