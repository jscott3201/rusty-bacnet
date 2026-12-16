use super::*;
use bacnet_objects::host::{AuditReporterState, EventNumbers};
use bacnet_transport::test_transport::TestTransport;

fn failure_flags() -> AuditOperationFlags {
    let mut flags = AuditOperationFlags::empty();
    flags.insert(AuditOperation::READ);
    flags.insert(AuditOperation::AUDITING_FAILURE);
    flags
}
pub(super) fn failure_database(confirmed: bool) -> ObjectDatabase {
    let mut db = database(confirmed);
    db.get_mut(&selected())
        .unwrap()
        .audit_reporter_mut()
        .expect("an Audit Reporter")
        .configure(
            AuditLevel::AUDIT_ALL,
            failure_flags(),
            confirmed,
            None,
            BACnetPriorityFilter::empty(),
            None,
        )
        .unwrap();
    db
}
fn expected_summary(count: u64, timestamp: BACnetTimeStamp) -> BACnetAuditNotification {
    let mut current = BytesMut::new();
    bacnet_encoding::primitives::encode_app_unsigned(&mut current, count);
    BACnetAuditNotification {
        source_timestamp: None,
        target_timestamp: Some(timestamp),
        source_device: BACnetRecipient::Device(oid(ObjectType::DEVICE, 123)),
        source_object: None,
        operation: AuditOperation::AUDITING_FAILURE,
        source_comment: None,
        target_comment: None,
        invoke_id: None,
        source_user_id: None,
        source_user_role: None,
        target_device: BACnetRecipient::Device(oid(ObjectType::DEVICE, 123)),
        target_object: None,
        target_property: None,
        target_priority: None,
        target_value: None,
        current_value: Some(current.to_vec()),
        result: None,
    }
}
pub(super) async fn complete_read(
    client: &Client,
    peer: &NetworkLayer<TestTransport>,
    requests: &mut bacnet_network::layer::ApduReceiver,
) {
    let read = start_read(
        client,
        peer.local_mac(),
        PropertyIdentifier::PRESENT_VALUE,
        None,
    );
    let request = receive(requests).await;
    let (invoke, rp) = read_request(&request);
    send(peer, &request.source_mac, ack(invoke, &rp)).await;
    assert!(read.await.unwrap().is_ok());
}

#[tokio::test(start_paused = true)]
async fn source_failure_permit_losses_wire_shape_reverse_completion_and_sequence_wrap() {
    let (peer, mut requests) = network().await;
    let (sink, mut records) = network().await;
    for confirmed in [false, true] {
        let mut db = failure_database(confirmed);
        for _ in 0..u16::MAX {
            db.next_event_sequence_number();
        }
        let mut node = node(db, &sink).await;
        node.start().await.unwrap();
        unclocked(&node).await;
        let client = client_of(&node);
        let owner = pool(&node);
        let permits: Vec<_> = (0..64).map(|_| owner.try_admit_audit().unwrap()).collect();
        let mut operations = Vec::new();
        for _ in 0..3 {
            let read = start_read(
                &client,
                peer.local_mac(),
                PropertyIdentifier::PRESENT_VALUE,
                None,
            );
            let request = receive(&mut requests).await;
            operations.push((read, request));
        }
        for (read, request) in operations.into_iter().rev() {
            let (invoke, rp) = read_request(&request);
            send(&peer, &request.source_mac, ack(invoke, &rp)).await;
            assert!(read.await.unwrap().is_ok());
        }
        assert!(records.try_recv().is_err());
        drop(permits);
        let envelope = receive(&mut records).await;
        let (summary, invoke) = notification(&envelope, confirmed);
        assert_eq!(
            summary,
            expected_summary(3, BACnetTimeStamp::SequenceNumber(65535))
        );
        if let Some(invoke_id) = invoke {
            send(
                &sink,
                &envelope.source_mac,
                Apdu::SimpleAck(SimpleAck {
                    invoke_id,
                    service_choice: ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION,
                }),
            )
            .await;
        }
        wait_until_for(WAIT, "Reliability is NO_FAULT_DETECTED", async || {
            reliability(&node).await == Reliability::NO_FAULT_DETECTED.to_raw()
        })
        .await;
        assert!(
            records.try_recv().is_err(),
            "ordinary records are never replayed"
        );
        node.stop().await.unwrap();
    }
    peer.stop().await.unwrap();
    sink.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn source_failure_pending_context_invalidates_without_another_read() {
    let (peer, mut requests) = network().await;
    let (sink, mut records) = network().await;
    for change in ["mode-aba", "level-aba", "filter-aba"] {
        let mut node = node(failure_database(true), &sink).await;
        node.start().await.unwrap();
        let client = client_of(&node);
        let permits: Vec<_> = (0..64)
            .map(|_| pool(&node).try_admit_audit().unwrap())
            .collect();
        complete_read(&client, &peer, &mut requests).await;
        let old_status;
        {
            let mut db = node.database.as_ref().unwrap().write().await;
            old_status = db
                .get(&selected())
                .unwrap()
                .audit_reporter()
                .unwrap()
                .status();
            let object = db.get_mut(&selected()).unwrap();
            let (level, flags, confirmed) = match change {
                "mode-aba" => (AuditLevel::AUDIT_ALL, failure_flags(), false),
                "level-aba" => (AuditLevel::NONE, failure_flags(), true),
                "filter-aba" => (
                    AuditLevel::AUDIT_ALL,
                    AuditOperationFlags::from_bits(1).unwrap(),
                    true,
                ),
                _ => unreachable!(),
            };
            object
                .audit_reporter_mut()
                .expect("an Audit Reporter")
                .configure(
                    level,
                    flags,
                    confirmed,
                    None,
                    BACnetPriorityFilter::empty(),
                    None,
                )
                .unwrap();
            object
                .audit_reporter_mut()
                .expect("an Audit Reporter")
                .configure(
                    AuditLevel::AUDIT_ALL,
                    failure_flags(),
                    true,
                    None,
                    BACnetPriorityFilter::empty(),
                    None,
                )
                .unwrap();
        }
        drop(permits);
        assert!(
            timeout(Duration::from_millis(30), records.recv())
                .await
                .is_err(),
            "{change}"
        );
        assert_eq!(node.coordinator.active_count().unwrap(), 0, "{change}");
        node.stop().await.unwrap();
        drop(old_status); // retained stale Arcs did not preserve validity
    }
    peer.stop().await.unwrap();
    sink.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn source_failure_pending_worker_stop_and_drop_reclaim_owner() {
    let (peer, mut requests) = network().await;
    let (sink, mut records) = network().await;
    for stop in [true, false] {
        let mut node = node(failure_database(true), &sink).await;
        node.start().await.unwrap();
        let client = client_of(&node);
        let weak_db = Arc::downgrade(node.database.as_ref().unwrap());
        let weak_source = Arc::downgrade(node.source_audit.as_ref().unwrap());
        let coordinator = Arc::clone(&node.coordinator);
        let permits: Vec<_> = (0..64)
            .map(|_| pool(&node).try_admit_audit().unwrap())
            .collect();
        complete_read(&client, &peer, &mut requests).await;
        if stop {
            node.stop().await.unwrap();
        }
        drop(node);
        drop(permits);
        wait_until_for(WAIT, "the database and source are dropped", async || {
            weak_db.upgrade().is_none() && weak_source.upgrade().is_none()
        })
        .await;
        assert_eq!(coordinator.active_count().unwrap(), 0);
        assert!(records.try_recv().is_err());
        drop(client);
    }
    peer.stop().await.unwrap();
    sink.stop().await.unwrap();
}
