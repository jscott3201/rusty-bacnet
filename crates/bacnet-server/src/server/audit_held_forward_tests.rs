//! Held unconfirmed notifications forwarded to the parent log once stored
//! (#3088): by the server's own pass, after a held job that failed, in
//! numbering order ahead of a batch stored after them, and as a failed
//! forward when the send fails.

use super::super::audit_forwarder::{ForwardBatch, held_payloads};
use super::super::audit_notification_tests::database;
use super::super::notification_transactions::{AUDIT_RESERVE, NotificationTransactions};
use super::*;
use bacnet_objects::audit::AuditBatchStage;
use bacnet_services::audit::AuditNotificationRequest;
use bacnet_types::constructed::BACnetAuditNotification;

const SINK: u32 = 7;

fn sink() -> ObjectIdentifier {
    oid(ObjectType::AUDIT_LOG, SINK)
}

/// A notification an invoke id tells apart.
fn numbered(id: u8) -> BACnetAuditNotification {
    let mut item = notification(AuditOperation::WRITE);
    item.invoke_id = Some(id);
    item
}

/// The notifications each forward carried, by invoke id, in send order.
fn forwarded(f: &Fixture) -> Vec<Vec<u8>> {
    f.requests()
        .iter()
        .map(|request| {
            AuditNotificationRequest::decode(&request.service_request)
                .unwrap()
                .notifications
                .iter()
                .filter_map(|item| item.invoke_id)
                .collect()
        })
        .collect()
}

/// Storage fails the log: a confirmed batch fails, and so does every
/// image, so the log holds a peer's unconfirmed batch until both are
/// cleared. Then `held` is sent, unconfirmed, and held.
async fn held_while_storage_fails(f: &Fixture, held: &[u8]) {
    f.store.fail.store(true, Ordering::Release);
    f.store.fail_images.store(true, Ordering::Release);
    let Some(Apdu::Error(_)) = f
        .confirmed(202, &[3], request_bytes(vec![numbered(90)]))
        .await
    else {
        panic!("a confirmed batch is refused while storage fails")
    };
    f.unconfirmed(request_bytes(held.iter().map(|id| numbered(*id)).collect()))
        .await;
    audit_log_settled(&f.server.db, sink()).await;
    settle().await;
    assert_eq!(count(&f.server.db, sink()).await.0, 0, "held, not stored");
    assert!(f.requests().is_empty(), "nothing held is forwarded");
}

/// Let the server's own passes run, a second of paused time at a time,
/// until `done` or `seconds` have passed.
async fn passes_until(f: &Fixture, seconds: u32, done: impl Fn(&Fixture) -> bool) {
    for _ in 0..seconds {
        if done(f) {
            return;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        audit_log_settled(&f.server.db, sink()).await;
        settle().await;
    }
}

/// Held while storage refuses, stored by the server's pass once storage
/// is back, and then forwarded to the parent: one request carrying the
/// held notification. Delete_On_Forward stays FALSE, so the record stays.
#[tokio::test(start_paused = true)]
async fn a_held_batch_is_forwarded_once_the_servers_pass_stores_it() {
    let mut f = ready().await;
    held_while_storage_fails(&f, &[1, 2]).await;
    f.store.fail.store(false, Ordering::Release);
    f.store.fail_images.store(false, Ordering::Release);
    passes_until(&f, 300, |f| !f.requests().is_empty()).await;
    assert_eq!(forwarded(&f), [vec![1, 2]]);
    assert_eq!(count(&f.server.db, sink()).await.0, 2, "stored");
    let request = &f.requests()[0];
    assert!(f.ack(request.invoke_id, &[2], request.service_choice));
    settle().await;
    assert_eq!(
        f.reliability().await,
        PropertyValue::Enumerated(Reliability::NO_FAULT_DETECTED.to_raw())
    );
    let db = f.server.db.read().await;
    assert_eq!(
        db.get(&sink())
            .unwrap()
            .read_property(PropertyIdentifier::DELETE_ON_FORWARD, None)
            .unwrap(),
        PropertyValue::Boolean(false)
    );
    drop(db);
    assert_eq!(
        f.store.committed().records.len(),
        2,
        "forwarding deletes none"
    );
    f.server.stop().await.unwrap();
}

/// A held chunk whose job fails is held again and not forwarded; a later
/// pass that stores it forwards it, once.
#[tokio::test(start_paused = true)]
async fn a_held_chunk_whose_job_fails_is_forwarded_only_once_stored() {
    let mut f = ready().await;
    held_while_storage_fails(&f, &[1]).await;
    let (_, spent) = count(&f.server.db, sink()).await;
    // Images land again, but appends still fail: each pass's held job
    // fails, spending its number, and the chunk is held again.
    f.store.fail_images.store(false, Ordering::Release);
    passes_until(&f, 120, |_| false).await;
    let (records, total) = count(&f.server.db, sink()).await;
    assert_eq!(records, 0);
    assert!(total > spent, "a held job was tried, and failed");
    assert!(
        f.requests().is_empty(),
        "a held chunk whose job fails is not forwarded"
    );

    f.store.fail.store(false, Ordering::Release);
    passes_until(&f, 300, |f| !f.requests().is_empty()).await;
    passes_until(&f, 10, |_| false).await;
    assert_eq!(forwarded(&f), [vec![1]], "forwarded once, once stored");
    assert_eq!(count(&f.server.db, sink()).await.0, 1);
    f.server.stop().await.unwrap();
}

/// A held forward that fails is a forwarding failure like any other:
/// COMMUNICATION_FAILURE, once the storage fault has cleared.
#[tokio::test(start_paused = true)]
async fn a_failed_forward_of_a_held_chunk_is_a_communication_failure() {
    let mut f = ready().await;
    held_while_storage_fails(&f, &[1]).await;
    f.wire.fail.store(true, Ordering::Release);
    f.store.fail.store(false, Ordering::Release);
    f.store.fail_images.store(false, Ordering::Release);
    passes_until(&f, 300, |f| !f.requests().is_empty()).await;
    // Past the forward's three-second deadline.
    tokio::time::sleep(Duration::from_secs(4)).await;
    settle().await;
    assert_eq!(forwarded(&f), [vec![1]]);
    assert_eq!(
        f.reliability().await,
        PropertyValue::Enumerated(Reliability::COMMUNICATION_FAILURE.to_raw())
    );
    f.server.stop().await.unwrap();
}

/// An Audit Log (instance 8) in a database of its own, which no server
/// pass reaches, forwarding to the fixture's parent, that has stored `held`
/// after holding them while storage failed: they are owed its parent.
async fn held_in_a_database_of_its_own(
    held: Vec<BACnetAuditNotification>,
) -> (Arc<RwLock<ObjectDatabase>>, ObjectIdentifier) {
    let store = Arc::new(HeldAuditStorage::default());
    let other = oid(ObjectType::AUDIT_LOG, 8);
    let db = database(store.clone(), 8);
    let count_held = held.len() as u64;
    db.write()
        .await
        .get_mut(&other)
        .and_then(|object| object.audit_log_mut())
        .map(|log| {
            log.set_parent(parent()).unwrap();
        })
        .expect("an Audit Log");
    // Storage fails the log, which then holds `held`.
    store.fail.store(true, Ordering::Release);
    store.fail_images.store(true, Ordering::Release);
    {
        let mut guard = db.write().await;
        let sink = guard
            .get_mut(&other)
            .and_then(|object| object.audit_log_mut())
            .and_then(|log| log.notification_sink())
            .unwrap();
        assert!(sink.store_notifications(&[numbered(90)], 2_000).is_err());
        let stage = sink
            .stage_notification_batch(held.into(), 2_000, None)
            .unwrap();
        assert!(matches!(stage, AuditBatchStage::Held), "{stage:?}");
    }
    store.fail.store(false, Ordering::Release);
    store.fail_images.store(false, Ordering::Release);
    let (_, spent) = count(&db, other).await;
    for second in 1..=10 {
        if count(&db, other).await.1 == spent + count_held {
            break;
        }
        db.write()
            .await
            .get_mut(&other)
            .and_then(|object| object.timed())
            .unwrap()
            .advance_monotonic_time(Duration::from_secs(100 * second));
        audit_log_settled(&db, other).await;
    }
    assert_eq!(
        count(&db, other).await.1,
        spent + count_held,
        "what was held is stored"
    );
    (db, other)
}

/// Held notifications a log stored reach the parent ahead of a batch
/// stored after them, whichever forward starts first: the batch's own
/// forward sends what is owed first. The log here sits in a database of
/// its own, which no server pass reaches, so only the batch's forward can
/// send the held ones.
#[tokio::test(start_paused = true)]
async fn held_records_reach_the_parent_ahead_of_a_batch_stored_after_them() {
    let mut f = ready().await;
    let (db, other) = held_in_a_database_of_its_own(vec![numbered(1), numbered(2)]).await;
    let forward = {
        let db = db.read().await;
        ForwardBatch::after_commit(&db, other, true, request_bytes(vec![numbered(3)]))
            .expect("the log forwards")
    };
    forward.start(
        f.server.test_network(),
        &f.server.notification_transactions,
        &f.server.device_bindings,
        1476,
    );
    settle().await;
    assert_eq!(forwarded(&f), [vec![1, 2], vec![3]]);
    f.server.stop().await.unwrap();
}

/// Held forwards never take the shared Audit permits below the reserve
/// (#3088): with 20 permits taken by other deliveries and 60 held records
/// owed, one request each, a forward sends only until half the pool is
/// free, so a write mandatory audit covers is still admitted. The rest stay
/// owed, in order, and go out as permits free on later starts, with a
/// batch stored meanwhile queued behind them.
#[tokio::test(start_paused = true)]
async fn held_forwards_leave_the_audit_reserve_and_send_the_rest_later() {
    let mut f = ready().await;
    // Small requests: one held notification each at this APDU limit.
    let max_apdu = 50;
    let held: Vec<_> = (1..=60).map(numbered).collect();
    assert!(request_bytes(vec![numbered(60)]).len() + 4 <= max_apdu as usize);
    assert!(request_bytes(vec![numbered(1), numbered(2)]).len() + 4 > max_apdu as usize);
    let (db, other) = held_in_a_database_of_its_own(held).await;
    let transactions = &f.server.notification_transactions;
    let others: Vec<_> = (0..20)
        .map(|_| transactions.try_admit_audit().unwrap())
        .collect();
    let start = |payload: Option<Bytes>| {
        let db = db.try_read().unwrap();
        let forward = match payload {
            Some(payload) => ForwardBatch::after_commit(&db, other, true, payload),
            None => ForwardBatch::held(&db, other),
        };
        forward.expect("the log forwards").start(
            f.server.test_network(),
            transactions,
            &f.server.device_bindings,
            max_apdu,
        );
    };
    start(None);
    settle().await;
    // The permit a write mandatory audit covers takes (the same admission
    // `audit_policy_precommit` makes).
    let write = transactions.try_admit_audit();
    assert!(write.is_ok(), "a mandatory-audit write is still admitted");
    drop(write);
    assert_eq!(
        f.requests().len(),
        64 - 20 - AUDIT_RESERVE,
        "stopped at the reserve"
    );
    assert_eq!(transactions.audit_resources().2, AUDIT_RESERVE);

    // A batch stored now goes behind what is still owed.
    start(Some(request_bytes(vec![numbered(100)])));
    settle().await;
    assert_eq!(
        f.requests().len(),
        12,
        "nothing more while the reserve holds"
    );

    // Permits free as the parent answers; each later start sends more.
    drop(others);
    let mut answered = 0;
    for _ in 0..10 {
        let requests = f.requests();
        for request in &requests[answered..] {
            assert!(f.ack(request.invoke_id, &[2], request.service_choice));
        }
        answered = requests.len();
        settle().await;
        start(None);
        settle().await;
        if f.requests().len() == answered {
            break;
        }
    }
    let mut expected: Vec<_> = (1..=60).map(|id| vec![id]).collect();
    expected.push(vec![100]);
    assert_eq!(forwarded(&f), expected, "all of it, in order");
    f.server.stop().await.unwrap();
}

/// At the reserve, an above-reserve admission takes nothing; one permit
/// above it, it takes exactly that one (#3088). The check comes before the
/// permit is taken, so a write mandatory audit covers is never refused
/// for a permit a held forward holds for a moment and gives back.
#[tokio::test]
async fn an_above_reserve_admission_takes_nothing_at_the_reserve() {
    let transactions = NotificationTransactions::new();
    let free = |t: &NotificationTransactions| t.audit_resources().2;
    let mut taken: Vec<_> = std::iter::repeat_with(|| transactions.try_admit_audit().unwrap())
        .take(free(&transactions) - AUDIT_RESERVE - 1)
        .collect();
    assert_eq!(free(&transactions), AUDIT_RESERVE + 1);
    let above = transactions.try_admit_audit_above_reserve();
    assert!(above.is_some(), "one above the reserve is admitted");
    assert_eq!(free(&transactions), AUDIT_RESERVE);
    assert!(transactions.try_admit_audit_above_reserve().is_none());
    assert_eq!(free(&transactions), AUDIT_RESERVE, "nothing taken");
    taken.push(transactions.try_admit_audit().unwrap());
    assert!(transactions.try_admit_audit_above_reserve().is_none());
    assert_eq!(free(&transactions), AUDIT_RESERVE - 1, "nothing taken");
}

/// A batch's own forward with nothing owed before it is admitted from the
/// whole pool, as before held forwards (#3088): below the reserve it is
/// still sent.
#[tokio::test(start_paused = true)]
async fn a_batch_with_nothing_owed_uses_the_whole_pool() {
    let mut f = ready().await;
    let transactions = &f.server.notification_transactions;
    let others: Vec<_> = (0..40)
        .map(|_| transactions.try_admit_audit().unwrap())
        .collect();
    assert!(transactions.audit_resources().2 < AUDIT_RESERVE);
    let forward = {
        let db = f.server.db.read().await;
        ForwardBatch::after_commit(&db, sink(), true, request_bytes(vec![numbered(5)]))
            .expect("the sink forwards")
    };
    forward.start(
        f.server.test_network(),
        transactions,
        &f.server.device_bindings,
        1476,
    );
    settle().await;
    assert_eq!(forwarded(&f), [vec![5]], "sent below the reserve");
    drop(others);
    f.server.stop().await.unwrap();
}

/// Held notifications are re-encoded into as many requests as the APDU
/// limit needs, each within it, in order; one too long to fit alone is a
/// request of its own, which the send refuses.
#[test]
fn held_notifications_are_split_at_the_apdu_limit() {
    let items: Vec<_> = (1..=40).map(numbered).collect();
    let limit = 200;
    let payloads = held_payloads(items.clone(), limit);
    assert!(payloads.len() > 1);
    let mut ids = Vec::new();
    for payload in &payloads {
        assert!(payload.len() <= limit, "{} > {limit}", payload.len());
        let request = AuditNotificationRequest::decode(payload).unwrap();
        ids.extend(
            request
                .notifications
                .iter()
                .filter_map(|item| item.invoke_id),
        );
    }
    assert_eq!(ids, (1..=40).collect::<Vec<_>>());
    // Whole: one request holds all of them when they fit.
    let whole = held_payloads(items.clone(), usize::MAX);
    assert_eq!(whole, [request_bytes(items)]);
    // Too long alone: a request of its own.
    let mut long = numbered(41);
    long.source_comment = Some("x".repeat(300));
    let alone = held_payloads(vec![numbered(1), long], limit);
    assert_eq!(alone.len(), 2);
    assert!(alone[1].len() > limit);
}
