//! Unconfirmed notifications held in memory while the log refuses
//! records (#2921 part B, item 2): held unstored and never answered for,
//! bounded by encoded octets with the newest dropped and counted, and
//! numbered and written, ahead of anything newer, once storage is back.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_encoding::constructed::encode_audit_notification;
use bacnet_types::constructed::BACnetAuditNotification;

use super::held::{HELD_CHUNK_NOTIFICATIONS, HELD_CHUNK_OCTETS};
use super::journal_tests::{
    INSTANCE, Images, clocked, fill_to_a_checkpoint, notification, numbers, record, served,
};
use super::staging_tests::block_on;
use super::test_support::storage;
use super::{AuditBatchStage, AuditLogObject, CompletedAuditReceipt, MAX_HELD_NOTIFICATION_OCTETS};
use crate::log_persistence::{LockPolicy, MemoryLogFiles};
use crate::traits::Timed;
use bacnet_types::enums::{ErrorClass, ErrorCode};
use bacnet_types::error::{Error, RemoteError};

/// A log whose storage refuses: the checkpoint a record made due failed,
/// and every image fails until `images.fail` is cleared.
pub(super) fn refusing(files: &MemoryLogFiles) -> (AuditLogObject, Arc<Images>, u8) {
    let images = Images::on(files);
    let mut log = clocked(
        AuditLogObject::new(INSTANCE, "AL-1", 200, images.clone(), LockPolicy::Require).unwrap(),
    );
    let id = fill_to_a_checkpoint(&mut log, files);
    images.fail.store(true, Ordering::SeqCst);
    log.add_record(record(id, 1_000)).unwrap();
    log.wait_for_commits();
    assert!(log.store.refusing(), "the checkpoint failed");
    (log, images, id + 1)
}

/// The server's passes at `seconds`, each followed by the jobs it queued.
fn passes(log: &mut AuditLogObject, seconds: &[u64]) {
    for second in seconds {
        log.advance_monotonic_time(Duration::from_secs(*second));
        log.wait_for_commits();
    }
}

fn unconfirmed(log: &mut AuditLogObject, batch: &[BACnetAuditNotification]) -> AuditBatchStage {
    log.stage_notification_batch(batch, 2_000, None).unwrap()
}

fn length(notification: &BACnetAuditNotification) -> usize {
    let mut octets = bytes::BytesMut::new();
    encode_audit_notification(notification, &mut octets).unwrap();
    octets.len()
}

/// The ids the notifications of the records the log serves carry.
fn ids(log: &AuditLogObject) -> Vec<u8> {
    use bacnet_types::constructed::BACnetAuditLogDatum;
    log.records()
        .iter()
        .filter_map(|record| match &record.record.datum {
            BACnetAuditLogDatum::AuditNotification(notification) => notification.invoke_id,
            _ => None,
        })
        .collect()
}

/// Held while storage refuses: not served, not answered for, and a
/// confirmed batch is refused as before. Once an image lands the held
/// notifications are numbered in arrival order, after every number given
/// out, and ahead of a batch that came later; a restart serves them.
#[test]
fn held_notifications_are_stored_once_storage_is_back_ahead_of_newer_ones() {
    let files = MemoryLogFiles::new();
    let (mut log, images, id) = refusing(&files);
    // The first pass writes the image at once, which fails.
    passes(&mut log, &[50]);
    let before = served(&log);
    for held in [id, id + 1] {
        let stage = unconfirmed(&mut log, &[notification(held, 0)]);
        assert!(matches!(stage, AuditBatchStage::Held), "{stage:?}");
    }
    assert_eq!(log.held_notifications(), 2);
    assert_eq!(served(&log), before, "nothing held is served");
    // A confirmed batch keeps its refusal: it is not held.
    let receipt = CompletedAuditReceipt::new(vec![1], 1_000).unwrap();
    let confirmed = log.stage_notification_batch(&[notification(90, 0)], 2_000, Some(receipt));
    assert!(
        matches!(&confirmed, Err(Error::Remote(RemoteError::Error { class, code }))
            if *class == ErrorClass::DEVICE && *code == ErrorCode::OPERATIONAL_PROBLEM),
        "expected DEVICE / OPERATIONAL_PROBLEM, got {confirmed:?}"
    );
    assert_eq!(log.held_notifications(), 2);
    let total = log.total_record_count();

    images.fail.store(false, Ordering::SeqCst);
    // The pass at 100 starts the wait; the one at 200 writes the image,
    // and the held notifications are staged once it has landed.
    passes(&mut log, &[100, 200]);
    // A batch that comes once storage is back waits for the held ones.
    let later = loop {
        match unconfirmed(&mut log, &[notification(id + 2, 0)]) {
            AuditBatchStage::Busy(wait) => block_on(wait),
            other => break other,
        }
    };
    let AuditBatchStage::Staged(later) = later else {
        panic!("{later:?}");
    };
    block_on(later.saved());
    log.finish_notification_batch(later).unwrap();
    assert_eq!(log.held_notifications(), 0);
    let served_ids = ids(&log);
    assert_eq!(&served_ids[served_ids.len() - 3..], &[id, id + 1, id + 2]);
    let numbered = numbers(&log);
    assert!(
        numbered[numbered.len() - 3..]
            .iter()
            .all(|number| *number > total)
    );
    let ended = served(&log);
    drop(log);
    let restarted =
        AuditLogObject::new(INSTANCE, "AL-1", 200, storage(&files), LockPolicy::Require).unwrap();
    assert_eq!(served(&restarted), ended);
}

/// The bound is encoded octets: notifications that bring what is held to
/// exactly [`MAX_HELD_NOTIFICATION_OCTETS`] are held, and one octet more
/// is dropped. The newest are the ones dropped, each counted.
#[test]
fn the_held_queue_holds_up_to_its_bound_and_drops_the_newest() {
    let files = MemoryLogFiles::new();
    let (mut log, _images, _) = refusing(&files);
    let padding = 10_000;
    let each = length(&notification(0, padding));
    let count = MAX_HELD_NOTIFICATION_OCTETS / each;
    let rest = MAX_HELD_NOTIFICATION_OCTETS - (count - 1) * each;
    assert!(rest >= each);
    let mut batch: Vec<_> = (0..count - 1)
        .map(|index| notification(index as u8, padding))
        .collect();
    // One octet over: dropped, the ones before it held.
    let over = notification(200, padding + rest - each + 1);
    assert_eq!(length(&over), rest + 1);
    batch.push(over);
    unconfirmed(&mut log, &batch);
    assert_eq!(log.held_notifications(), count - 1);
    assert_eq!(log.held_notifications_dropped(), 1);
    // Exactly at the bound: held.
    let fills = notification(201, padding + rest - each);
    assert_eq!(length(&fills), rest);
    unconfirmed(&mut log, &[fills]);
    assert_eq!(log.held_notifications(), count);
    assert_eq!(log.held_notifications_dropped(), 1);
    // Anything more is the newest, and dropped.
    unconfirmed(&mut log, &[notification(202, 0), notification(203, 0)]);
    assert_eq!(log.held_notifications(), count);
    assert_eq!(log.held_notifications_dropped(), 3);
    assert_eq!(
        log.held
            .notifications
            .back()
            .and_then(|held| held.invoke_id),
        Some(201)
    );
    assert_eq!(
        log.held
            .notifications
            .front()
            .and_then(|held| held.invoke_id),
        Some(0)
    );
}

/// What is held waits for an image that lands: an image that fails, or
/// one still being written, stages none of it and spends none of its
/// numbers, and a batch that comes meanwhile is held, not staged behind
/// the image. Once an image has landed, a held job that storage fails
/// spends its numbers, and its notifications are held again, ahead of
/// any held since, to be numbered afresh.
#[test]
fn held_notifications_wait_for_an_image_that_lands_and_a_failed_job_holds_them_again() {
    let files = MemoryLogFiles::new();
    let (mut log, images, id) = refusing(&files);
    unconfirmed(&mut log, &[notification(id, 0), notification(id + 1, 0)]);
    let total = log.total_record_count();
    let (reached, go) = images.hold();
    log.advance_monotonic_time(Duration::from_secs(100));
    reached
        .recv_timeout(Duration::from_secs(10))
        .expect("the image was begun");
    let stage = unconfirmed(&mut log, &[notification(id + 2, 0)]);
    assert!(matches!(stage, AuditBatchStage::Held), "{stage:?}");
    go.send(()).unwrap();
    log.wait_for_commits();
    // The pass at 200 starts the wait; the one at 300 fails again.
    passes(&mut log, &[200, 300]);
    assert_eq!(log.held_notifications(), 3);
    assert_eq!(log.total_record_count(), total, "no held number is spent");

    // An image lands at 500; the held job then fails once.
    images.fail.store(false, Ordering::SeqCst);
    let (reached, go) = images.hold();
    log.advance_monotonic_time(Duration::from_secs(400));
    log.advance_monotonic_time(Duration::from_secs(500));
    reached
        .recv_timeout(Duration::from_secs(10))
        .expect("the image was begun");
    go.send(()).unwrap();
    log.wait_for_commits();
    assert_eq!(log.held_notifications(), 3, "nothing staged at that pass");
    images.inner.fail_next();
    passes(&mut log, &[600]);
    let _ = crate::durable::DurableWrites::settle_forgotten_writes(&mut log);
    log.wait_for_commits();
    assert_eq!(log.held_notifications(), 3, "held again");
    let spent = log.total_record_count();
    assert_eq!(spent, total + 3, "the failed job's numbers are spent");
    passes(&mut log, &[1_000, 2_000, 3_000]);
    assert_eq!(log.held_notifications(), 0);
    let served_ids = ids(&log);
    assert_eq!(&served_ids[served_ids.len() - 3..], &[id, id + 1, id + 2]);
    let numbered = numbers(&log);
    assert!(
        numbered[numbered.len() - 3..]
            .iter()
            .all(|number| *number > spent)
    );
}

/// Storage that failed is back: after a first image failed at the pass
/// at 50, the one at 200 lands while still being written as its pass
/// looks at what is held, so it stages none of it.
fn back(log: &mut AuditLogObject, images: &Images) {
    images.fail.store(false, Ordering::SeqCst);
    passes(log, &[100]);
    let (reached, go) = images.hold();
    log.advance_monotonic_time(Duration::from_secs(200));
    reached
        .recv_timeout(Duration::from_secs(10))
        .expect("the image was begun");
    go.send(()).unwrap();
    log.wait_for_commits();
}

/// What is held is staged a peer batch at a time: 256 notifications at
/// most, the next only once that chunk's job has run.
#[test]
fn held_notifications_are_staged_at_most_a_peer_batch_of_them_at_a_time() {
    let files = MemoryLogFiles::new();
    let (mut log, images, _) = refusing(&files);
    passes(&mut log, &[50]);
    let batch: Vec<_> = (0..=HELD_CHUNK_NOTIFICATIONS)
        .map(|index| notification(index as u8, index / 256))
        .collect();
    unconfirmed(&mut log, &batch);
    assert_eq!(log.held_notifications(), HELD_CHUNK_NOTIFICATIONS + 1);
    back(&mut log, &images);
    let total = log.total_record_count();
    log.advance_monotonic_time(Duration::from_secs(300));
    assert_eq!(log.held_notifications(), 1, "one chunk staged");
    log.wait_for_commits();
    log.advance_monotonic_time(Duration::from_secs(301));
    assert_eq!(log.held_notifications(), 0);
    passes(&mut log, &[302, 303]);
    // Stored or merged into the records the log held (whose ids some
    // share), none dropped.
    assert_eq!(log.held_notifications_dropped(), 0);
    assert!(log.total_record_count() > total);
    assert!(!log.store.storage_fault());
}

/// A chunk holds up to [`HELD_CHUNK_OCTETS`] of encoded notifications:
/// ones that bring it to exactly that are staged together, and the next
/// waits for the chunk after.
#[test]
fn a_chunk_of_held_notifications_holds_up_to_its_octets() {
    let files = MemoryLogFiles::new();
    let (mut log, images, _) = refusing(&files);
    passes(&mut log, &[50]);
    let padding = 10_000;
    let each = length(&notification(0, padding));
    let fit = HELD_CHUNK_OCTETS / each;
    let rest = HELD_CHUNK_OCTETS - (fit - 1) * each;
    let mut batch: Vec<_> = (0..fit - 1)
        .map(|index| notification(index as u8, padding))
        .collect();
    let last = notification(100, padding + rest - each);
    assert_eq!(length(&last), rest);
    batch.push(last);
    batch.push(notification(101, 0));
    unconfirmed(&mut log, &batch);
    back(&mut log, &images);
    log.advance_monotonic_time(Duration::from_secs(300));
    assert_eq!(
        log.held_notifications(),
        1,
        "exactly the chunk's octets staged"
    );
    log.wait_for_commits();
    passes(&mut log, &[301, 302]);
    assert_eq!(log.held_notifications(), 0);
}

/// A log whose storage came back while an image was written, holding
/// `held` from the outage, with a confirmed batch stored behind that
/// image: the batch made a checkpoint due, which the writer has begun and
/// is held in `begin_image`, set to fail. Nothing has asked whether the
/// log refuses since the image landed, so the retry wait still runs.
/// Returns the log, its images, the next free id, and the sender that
/// lets the checkpoint go.
fn a_failing_checkpoint_in_flight(
    files: &MemoryLogFiles,
    held: &[BACnetAuditNotification],
) -> (AuditLogObject, Arc<Images>, u8, std::sync::mpsc::Sender<()>) {
    let (mut log, images, id) = refusing(files);
    passes(&mut log, &[50]);
    if !held.is_empty() {
        assert!(matches!(unconfirmed(&mut log, held), AuditBatchStage::Held));
    }
    images.fail.store(false, Ordering::SeqCst);
    passes(&mut log, &[100]);
    let (reached, go) = images.hold();
    log.advance_monotonic_time(Duration::from_secs(200));
    reached
        .recv_timeout(Duration::from_secs(10))
        .expect("the image was begun");
    // Past a checkpoint's length on its own, with ids clear of the rest.
    assert!(id < 200);
    let big: Vec<_> = (200..212).map(|id| notification(id, 10_000)).collect();
    let receipt = CompletedAuditReceipt::new(vec![1], 1_000).unwrap();
    let Ok(AuditBatchStage::Staged(batch)) =
        log.stage_notification_batch(&big, 2_000, Some(receipt))
    else {
        panic!("the confirmed batch is staged behind the image");
    };
    let (reached, checkpoint) = images.hold();
    go.send(()).unwrap();
    reached
        .recv_timeout(Duration::from_secs(10))
        .expect("the checkpoint was begun");
    images.fail.store(true, Ordering::SeqCst);
    block_on(batch.saved());
    log.finish_notification_batch(batch).unwrap();
    assert!(!log.store.storage_fault(), "the image landed");
    (log, images, id, checkpoint)
}

/// Let the checkpoint fail, and wait for it, as the log next asks
/// whether it refuses: after the check for a storage fault, before the
/// change is queued.
fn fail_inside_the_window(log: &mut AuditLogObject, checkpoint: std::sync::mpsc::Sender<()>) {
    log.store.before_refusing(move |store| {
        checkpoint.send(()).unwrap();
        store.idle().block();
    });
}

/// A held chunk refused because storage failed after the check for a
/// fault is held again, not dropped as one the log no longer takes; the
/// batch that staged it is held behind it, and both are stored in order
/// once storage is back.
#[test]
fn a_held_chunk_refused_as_storage_fails_meanwhile_is_held_again() {
    let files = MemoryLogFiles::new();
    let (mut log, images, id, checkpoint) =
        a_failing_checkpoint_in_flight(&files, &[notification(150, 0)]);
    assert!(id < 150, "the held id is clear of the records'");
    fail_inside_the_window(&mut log, checkpoint);
    let stage = unconfirmed(&mut log, &[notification(id, 0)]);
    assert!(matches!(stage, AuditBatchStage::Held), "{stage:?}");
    assert!(log.store.storage_fault(), "the checkpoint failed");
    assert_eq!(log.held_notifications(), 2);
    assert_eq!(log.held_notifications_dropped(), 0);
    images.fail.store(false, Ordering::SeqCst);
    passes(&mut log, &[1_000, 2_000, 3_000, 4_000]);
    assert_eq!(log.held_notifications(), 0);
    let served_ids = ids(&log);
    assert_eq!(&served_ids[served_ids.len() - 2..], &[150, id]);
}

/// A peer's unconfirmed batch refused because storage failed after the
/// check for a fault is held, not lost.
#[test]
fn an_unconfirmed_batch_refused_as_storage_fails_meanwhile_is_held() {
    let files = MemoryLogFiles::new();
    let (mut log, images, id, checkpoint) = a_failing_checkpoint_in_flight(&files, &[]);
    fail_inside_the_window(&mut log, checkpoint);
    let stage = log.stage_notification_batch(&[notification(id, 0)], 2_000, None);
    assert!(matches!(stage, Ok(AuditBatchStage::Held)), "{stage:?}");
    assert_eq!(log.held_notifications(), 1);
    images.fail.store(false, Ordering::SeqCst);
    passes(&mut log, &[1_000, 2_000, 3_000, 4_000]);
    assert_eq!(log.held_notifications(), 0);
    assert_eq!(ids(&log).last(), Some(&id));
}

/// As [`a_failing_checkpoint_in_flight`], with the retry wait reset:
/// asking whether the log refuses, once an image has landed, resets it,
/// as the next change would. A refusal inside the window then starts a
/// fresh image at once, which fails too.
fn a_failing_checkpoint_in_flight_and_no_wait(
    files: &MemoryLogFiles,
    held: &[BACnetAuditNotification],
) -> (AuditLogObject, Arc<Images>, u8, std::sync::mpsc::Sender<()>) {
    let (mut log, images, id, checkpoint) = a_failing_checkpoint_in_flight(files, held);
    assert!(!log.store.refusing());
    (log, images, id, checkpoint)
}

/// An unconfirmed batch whose refusal starts the image that answers a
/// failure is held, not queued behind that image, which fails: nothing
/// is lost and no number spent.
#[test]
fn an_unconfirmed_batch_is_not_queued_behind_the_image_its_refusal_starts() {
    let files = MemoryLogFiles::new();
    let (mut log, images, id, checkpoint) = a_failing_checkpoint_in_flight_and_no_wait(&files, &[]);
    fail_inside_the_window(&mut log, checkpoint);
    let total = log.total_record_count();
    let failed = images.failed.load(Ordering::SeqCst);
    let stage = log.stage_notification_batch(&[notification(id, 0)], 2_000, None);
    assert!(matches!(stage, Ok(AuditBatchStage::Held)), "{stage:?}");
    log.wait_for_commits();
    assert!(
        images.failed.load(Ordering::SeqCst) > failed,
        "the refusal started an image, which failed"
    );
    assert_eq!(log.held_notifications(), 1);
    assert_eq!(log.total_record_count(), total, "no number spent");
    images.fail.store(false, Ordering::SeqCst);
    passes(&mut log, &[1_000, 2_000, 3_000, 4_000]);
    assert_eq!(log.held_notifications(), 0);
    assert_eq!(ids(&log).last(), Some(&id));
}

/// The same for a held chunk: held again, not queued behind the image.
#[test]
fn a_held_chunk_is_not_queued_behind_the_image_its_refusal_starts() {
    let files = MemoryLogFiles::new();
    let (mut log, images, id, checkpoint) =
        a_failing_checkpoint_in_flight_and_no_wait(&files, &[notification(150, 0)]);
    assert!(id < 150, "the held id is clear of the records'");
    fail_inside_the_window(&mut log, checkpoint);
    let total = log.total_record_count();
    let stage = unconfirmed(&mut log, &[notification(id, 0)]);
    assert!(matches!(stage, AuditBatchStage::Held), "{stage:?}");
    log.wait_for_commits();
    assert_eq!(log.held_notifications(), 2);
    assert_eq!(log.total_record_count(), total, "no number spent");
    images.fail.store(false, Ordering::SeqCst);
    passes(&mut log, &[1_000, 2_000, 3_000, 4_000]);
    assert_eq!(log.held_notifications(), 0);
    let served_ids = ids(&log);
    assert_eq!(&served_ids[served_ids.len() - 2..], &[150, id]);
}
