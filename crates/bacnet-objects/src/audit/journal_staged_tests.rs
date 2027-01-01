//! Staged changes and the image from memory that answers a failure
//! (#2921 part 2, PR 5c, review B1): an image of the state the log serves
//! never takes the place of a staged change that storage holds or may yet
//! hold, and a job whose change such an image dropped before it was
//! stored fails, spends its numbers, and is followed by an image that
//! counts past them. In every case what the log answered for is what a
//! restart serves, and no number is given out twice.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::primitives::PropertyValue;

use super::journal_tests::{
    INSTANCE, Images, clocked, fill_to_a_checkpoint, notification, numbers, record, served,
};
use super::staging_tests::{block_on, staged, staged_write};
use super::test_support::storage;
use super::{AuditLogObject, CompletedAuditReceipt};
use crate::durable::{DurableWrites, PendingWrite};
use crate::log_persistence::store::delta::Pending;
use crate::log_persistence::{LockPolicy, MemoryLogFiles};
use crate::traits::{BACnetObject, Timed};

const WAIT: Duration = Duration::from_secs(10);

/// A log on `images`, filled until its next record of 1,000 octets makes a
/// checkpoint due; returns the log and that record's id.
fn near_a_checkpoint(files: &MemoryLogFiles, images: &Arc<Images>) -> (AuditLogObject, u8) {
    let mut log = clocked(
        AuditLogObject::new(INSTANCE, "AL-1", 200, images.clone(), LockPolicy::Require).unwrap(),
    );
    let id = fill_to_a_checkpoint(&mut log, files);
    (log, id)
}

/// Until the log's storage refuses, as it does once a job has failed.
fn until_refusing(log: &mut AuditLogObject) {
    let deadline = Instant::now() + WAIT;
    while !log.store.refusing() {
        assert!(Instant::now() < deadline, "storage did not fail");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The passes that land the image from memory a failure is owed.
fn land_the_image(log: &mut AuditLogObject) {
    log.wait_for_commits();
    for second in [100, 200] {
        log.advance_monotonic_time(Duration::from_secs(second));
        log.wait_for_commits();
    }
    assert!(!log.store.refusing(), "the image from memory landed");
}

/// The log's next record follows every number it gave out, and a restart
/// serves what the log served.
fn restart_serves_it(mut log: AuditLogObject, files: &MemoryLogFiles) {
    let total = log.total_record_count();
    assert_eq!(log.add_record(record(99, 0)).unwrap(), Some(total + 1));
    let before = served(&log);
    drop(log);
    let restarted =
        AuditLogObject::new(INSTANCE, "AL-1", 200, storage(files), LockPolicy::Require).unwrap();
    assert_eq!(served(&restarted), before);
}

/// B1 (a): a batch is staged while the checkpoint an earlier record made
/// due runs; the checkpoint fails, and the server's pass comes while the
/// batch's job has not yet taken the queue. The pass leaves the batch
/// alone: it queues no image from memory, which would drop the batch's
/// transaction. The batch's job, finding storage refusing, fails with
/// that: the batch is refused, its number spent, never answered for while
/// storage lacks it. The test fails if the job ran before the pass.
#[test]
fn a_batch_staged_behind_a_failing_checkpoint_is_refused_not_answered_for() {
    let files = MemoryLogFiles::new();
    let images = Images::on(&files);
    let (mut log, id) = near_a_checkpoint(&files, &images);
    let (reached, go) = images.hold();
    log.add_record(record(id, 1_000)).unwrap();
    reached.recv_timeout(WAIT).expect("the checkpoint was due");
    let receipt = CompletedAuditReceipt::new(vec![id + 1], 1_000).unwrap();
    let batch =
        staged(log.stage_notification_batch(&[notification(id + 1, 0)], 2_000, Some(receipt)));
    let total = log.total_record_count();
    // The batch's job waits before it takes the queue, as a writer woken
    // late does; the checkpoint fails meanwhile.
    log.store.set_late(Duration::from_secs(2));
    images.fail.store(true, Ordering::SeqCst);
    go.send(()).unwrap();
    until_refusing(&mut log);
    // Images land from here; the pass comes before the batch's job runs.
    images.fail.store(false, Ordering::SeqCst);
    log.advance_monotonic_time(Duration::from_secs(1));
    assert!(
        !batch.saved().is_ready(),
        "the pass came before the job ran"
    );
    assert!(
        log.store.refusing(),
        "the pass queued no image over the batch"
    );
    block_on(batch.saved());
    log.store.set_late(Duration::ZERO);
    let error = log.finish_notification_batch(batch).unwrap_err();
    assert!(error.to_string().contains("failed earlier"), "{error}");
    assert_eq!(log.total_record_count(), total + 1, "its number is spent");
    assert!(!numbers(&log).contains(&(total + 1)));
    land_the_image(&mut log);
    restart_serves_it(log, &files);
}

/// B1 (b): a request's staged Description write is appended and
/// synchronized, and the checkpoint it made due fails; the server's pass
/// comes before the request makes the write. The pass writes no image of
/// the state served, which lacks the write, so the write the request then
/// makes is in storage, and a restart serves it.
#[test]
fn a_write_stored_before_its_checkpoint_failed_stays_stored_through_a_pass() {
    let files = MemoryLogFiles::new();
    let images = Images::on(&files);
    let (mut log, _) = near_a_checkpoint(&files, &images);
    images.fail.store(true, Ordering::SeqCst);
    let text = "d".repeat(4_000);
    let value = PropertyValue::CharacterString(text.clone());
    let wait = staged_write(log.stage_writes(&[PendingWrite {
        property: PropertyIdentifier::DESCRIPTION,
        array_index: None,
        value: value.clone(),
    }]));
    block_on(wait.clone());
    log.wait_for_commits();
    assert!(
        images.failed.load(Ordering::SeqCst) > 0,
        "the write made a checkpoint due, which failed"
    );
    images.fail.store(false, Ordering::SeqCst);
    log.advance_monotonic_time(Duration::from_secs(1));
    log.wait_for_commits();
    log.write_property(PropertyIdentifier::DESCRIPTION, None, value.clone(), None)
        .unwrap();
    log.release_staged_write(&wait);
    assert_eq!(
        log.read_property(PropertyIdentifier::DESCRIPTION, None)
            .unwrap(),
        value
    );
    land_the_image(&mut log);
    restart_serves_it(log, &files);
}

/// B1, the writer's side: an image from memory queued before the writer
/// takes a staged batch drops the batch's transaction, and the batch's job
/// then fails, though the image it wrote landed. The batch, unconfirmed,
/// is held to be stored later (#3088), its number spent, and the log has
/// storage written again with the count past it at once, so the next
/// record's number follows on from storage's and a restart serves it.
#[test]
fn an_unconfirmed_batch_whose_change_an_image_from_memory_dropped_is_held() {
    let files = MemoryLogFiles::new();
    let images = Images::on(&files);
    let (mut log, id) = near_a_checkpoint(&files, &images);
    let (reached, go) = images.hold();
    log.add_record(record(id, 1_000)).unwrap();
    reached.recv_timeout(WAIT).expect("the checkpoint was due");
    let batch = staged(log.stage_notification_batch(&[notification(id + 1, 0)], 2_000, None));
    let total = log.total_record_count();
    // Nothing the log does queues this image now; a stray one would.
    let image = log.current_snapshot();
    log.store.resync(image);
    go.send(()).unwrap();
    block_on(batch.saved());
    assert_eq!(
        log.finish_notification_batch(batch).unwrap(),
        (super::ConfirmedAuditNotificationOutcome::Stored, false),
        "held, not stored"
    );
    assert_eq!(log.held_notifications(), 1);
    assert_eq!(log.total_record_count(), total + 1, "its number is spent");
    log.wait_for_commits();
    restart_serves_it(log, &files);
}

/// The rule `AuditStore::resync` keeps, checked in a debug build: an
/// image from memory is queued with one change job at most still to run,
/// the log's own staged change, which the image drops (as in the test
/// above). A second would fail too, for a change no path meant to drop.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "one change job at most")]
fn an_image_from_memory_over_two_unrun_change_jobs_is_a_bug() {
    let files = MemoryLogFiles::new();
    let images = Images::on(&files);
    let (mut log, id) = near_a_checkpoint(&files, &images);
    let (reached, _go) = images.hold();
    log.add_record(record(id, 1_000)).unwrap();
    reached.recv_timeout(WAIT).expect("the checkpoint was due");
    let _batch = staged(log.stage_notification_batch(&[notification(id + 1, 0)], 2_000, None));
    // A second change job, which no path of the log queues beside a
    // staged one.
    let _stray = log.store.queue(&Pending::default());
    let image = log.current_snapshot();
    log.store.resync(image);
}
