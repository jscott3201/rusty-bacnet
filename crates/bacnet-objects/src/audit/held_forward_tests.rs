//! Held notifications, once stored, owed a forward to the parent log
//! (#3088), and an unconfirmed batch whose own job fails, held again.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_types::constructed::{BACnetAuditNotification, BACnetDeviceObjectReference};
use bacnet_types::enums::{ObjectType, Reliability};
use bacnet_types::primitives::ObjectIdentifier;

use super::held_tests::refusing;
use super::journal_tests::{INSTANCE, Images, clocked, notification};
use super::staging_tests::block_on;
use super::storage_fault_tests::fault;
use super::{
    AuditBatchStage, AuditLogForwarding, AuditLogObject, ConfirmedAuditNotificationOutcome,
    MAX_HELD_NOTIFICATION_OCTETS,
};
use crate::log_persistence::{LockPolicy, MemoryLogFiles};
use crate::traits::{AuditLog, Timed};

fn parent() -> BACnetDeviceObjectReference {
    BACnetDeviceObjectReference {
        device_identifier: Some(ObjectIdentifier::new(ObjectType::DEVICE, 20).unwrap()),
        object_identifier: ObjectIdentifier::new(ObjectType::AUDIT_LOG, 7).unwrap(),
    }
}

fn forwarding(log: &AuditLogObject) -> Arc<AuditLogForwarding> {
    AuditLog::forwarding(log).expect("a parent is set")
}

/// The ids of the notifications owed a forward, taking them.
fn owed(forwarding: &AuditLogForwarding) -> Vec<u8> {
    forwarding.owed(|held| held.iter().filter_map(|held| held.invoke_id).collect())
}

fn passes(log: &mut AuditLogObject, seconds: &[u64]) {
    for second in seconds {
        log.advance_monotonic_time(Duration::from_secs(*second));
        log.wait_for_commits();
    }
}

fn unconfirmed(log: &mut AuditLogObject, batch: &[BACnetAuditNotification]) -> AuditBatchStage {
    log.stage_notification_batch(batch, 2_000, None).unwrap()
}

/// Held notifications are owed their forward once a job stores them, in
/// the order they came, and not while that job fails: a chunk held again
/// is owed nothing until a later pass stores it.
#[test]
fn a_held_chunk_is_owed_its_forward_only_once_stored() {
    let files = MemoryLogFiles::new();
    let (mut log, images, id) = refusing(&files);
    log.set_member_of(Some(parent()));
    let forwarding = forwarding(&log);
    passes(&mut log, &[50]);
    let stage = unconfirmed(&mut log, &[notification(id, 0), notification(id + 1, 0)]);
    assert!(matches!(stage, AuditBatchStage::Held), "{stage:?}");
    assert!(owed(&forwarding).is_empty(), "nothing held is owed");

    // An image lands at 200; the held job at the pass after fails once.
    images.fail.store(false, Ordering::SeqCst);
    passes(&mut log, &[100]);
    let (reached, go) = images.hold();
    log.advance_monotonic_time(Duration::from_secs(200));
    reached
        .recv_timeout(Duration::from_secs(10))
        .expect("the image was begun");
    go.send(()).unwrap();
    log.wait_for_commits();
    images.inner.fail_next();
    passes(&mut log, &[300]);
    let _ = crate::durable::DurableWrites::settle_forgotten_writes(&mut log);
    log.wait_for_commits();
    assert_eq!(log.held_notifications(), 2, "held again");
    assert!(owed(&forwarding).is_empty(), "a failed job owes nothing");

    passes(&mut log, &[1_000, 2_000, 3_000]);
    assert_eq!(log.held_notifications(), 0);
    assert_eq!(owed(&forwarding), [id, id + 1]);
    assert!(owed(&forwarding).is_empty(), "taken once");
}

/// The hand-off is bounded as the held queue is: a chunk past it is not
/// kept, and counts as a failed forward (COMMUNICATION_FAILURE).
#[test]
fn a_chunk_past_the_owed_bound_is_a_failed_forward() {
    let files = MemoryLogFiles::new();
    let mut log = clocked(
        AuditLogObject::new(
            INSTANCE,
            "AL-1",
            200,
            Images::on(&files),
            LockPolicy::Require,
        )
        .unwrap(),
    );
    log.set_member_of(Some(parent()));
    let forwarding = forwarding(&log);
    forwarding.status().set_configured(true);
    forwarding.owe(vec![notification(1, 0)], MAX_HELD_NOTIFICATION_OCTETS);
    assert_eq!(fault(&log), (Reliability::NO_FAULT_DETECTED, false));
    forwarding.owe(vec![notification(2, 0)], 1);
    assert_eq!(fault(&log), (Reliability::COMMUNICATION_FAILURE, true));
    assert_eq!(owed(&forwarding), [1]);
    // Taken, the bound is free again.
    forwarding.owe(vec![notification(3, 0)], MAX_HELD_NOTIFICATION_OCTETS);
    assert_eq!(owed(&forwarding), [3]);
}

/// An unconfirmed batch staged while storage showed no fault, whose own
/// job then fails, is held, not lost (#3088): the request ends as a held
/// one does, and the batch is stored once storage is back, then owed its
/// forward. A confirmed batch whose job fails is refused as before.
#[test]
fn an_unconfirmed_batch_whose_own_job_fails_is_held_and_stored_later() {
    let files = MemoryLogFiles::new();
    let images = Images::on(&files);
    let mut log = clocked(
        AuditLogObject::new(INSTANCE, "AL-1", 200, images.clone(), LockPolicy::Require).unwrap(),
    );
    log.set_member_of(Some(parent()));
    let forwarding = forwarding(&log);
    // Every image fails too, so storage stays failed until the test says.
    images.fail.store(true, Ordering::SeqCst);
    images.inner.fail_next();
    let AuditBatchStage::Staged(staged) = unconfirmed(&mut log, &[notification(7, 0)]) else {
        panic!("staged: storage showed no fault");
    };
    block_on(staged.saved());
    assert_eq!(
        log.finish_notification_batch(staged).unwrap(),
        (ConfirmedAuditNotificationOutcome::Stored, false),
        "nothing stored now, nothing to forward"
    );
    assert_eq!(log.held_notifications(), 1, "held again");
    assert!(log.store.storage_fault());
    assert!(log.records().is_empty());
    assert!(owed(&forwarding).is_empty());

    images.fail.store(false, Ordering::SeqCst);
    passes(&mut log, &[100, 200, 300, 400, 500]);
    assert_eq!(log.held_notifications(), 0);
    assert_eq!(log.records().len(), 1, "stored");
    assert_eq!(owed(&forwarding), [7]);

    // A confirmed batch whose job fails keeps its refusal.
    images.inner.fail_next();
    let receipt = super::CompletedAuditReceipt::new(vec![1], 1_000).unwrap();
    let AuditBatchStage::Staged(staged) = log
        .stage_notification_batch(&[notification(8, 0)], 2_000, Some(receipt))
        .unwrap()
    else {
        panic!("staged");
    };
    block_on(staged.saved());
    assert!(log.finish_notification_batch(staged).is_err());
    assert_eq!(log.held_notifications(), 0, "a confirmed batch is not held");
}
