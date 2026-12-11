use super::*;
use crate::{Node, read_only_server};
use bacnet_transport::link::Prebuilt;
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::test_transport::{SendMode, TestTransport};
use tokio::sync::{Notify, Semaphore};

/// `inner` with a unicast that tells `entered` and then waits for a permit
/// from `gate` before it goes on, and a B/IP broadcast endpoint at the
/// limited broadcast, port 30001.
pub(super) fn gated(
    inner: LoopbackTransport,
    entered: Arc<Notify>,
    gate: Arc<Semaphore>,
) -> TestTransport {
    TestTransport::builder()
        .inner(inner)
        .unicast(SendMode::Forward)
        .broadcast(SendMode::Forward)
        .on_bip_broadcast_endpoint(|| Some("255.255.255.255:30001".parse().unwrap()))
        .on_send(move |frame| {
            let gate = Arc::clone(&gate);
            if !frame.broadcast {
                entered.notify_one();
            }
            async move {
                if !frame.broadcast {
                    gate.acquire().await.unwrap().forget();
                }
                Ok(())
            }
        })
        .build()
}

#[tokio::test(start_paused = true)]
async fn source_read_queued_egress_is_owned_before_caller_cancellation() {
    let source_mac = encode_bip_mac([127, 0, 0, 1], 30001);
    let peer_mac = encode_bip_mac([127, 0, 0, 1], 30002);
    let (transport, peer) = LoopbackTransport::pair(source_mac.to_vec(), peer_mac.to_vec());
    let entered = Arc::new(Notify::new());
    let gate = Arc::new(Semaphore::new(0));
    let mut session = Node::builder(Prebuilt::new(gated(
        transport,
        Arc::clone(&entered),
        Arc::clone(&gate),
    )))
    .device(crate::DeviceIdentity::new(123, 42).unwrap())
    .database(database(false))
    .server(read_only_server())
    .source_audit_reporter(selected())
    .build()
    .await
    .unwrap();
    session.source_audit_bindings.push((
        oid(ObjectType::DEVICE, 999),
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, 30002),
    ));
    Arc::get_mut(session.database.as_mut().unwrap())
        .unwrap()
        .get_mut()
        .get_mut(&oid(ObjectType::DEVICE, 123))
        .unwrap()
        .device_authority_internal()
        .unwrap()
        .provision_audit_recipient(BACnetRecipient::Device(oid(ObjectType::DEVICE, 999)))
        .unwrap();
    let mut peer = NetworkLayer::new(peer);
    let mut received = peer.start().await.unwrap();
    session.start().await.unwrap();
    // Hold an unrelated egress command in transport, leaving RP in the queue.
    let blocker = session
        .egress
        .as_ref()
        .unwrap()
        .admit_apdu(
            vec![0x10, 8],
            bacnet_endpoint_core::endpoint_ingress::EndpointApduDestination::Direct {
                destination_mac: peer_mac.into_iter().collect(),
            },
            false,
            NetworkPriority::Normal,
            Vec::new(),
            None,
        )
        .unwrap();
    timeout(WAIT, entered.notified()).await.unwrap();
    let client = client_of(&session);
    let caller = start_read(&client, &peer_mac, PropertyIdentifier::PRESENT_VALUE, None);
    eventually(WAIT, "the request holds its lease", async || {
        session.active_leases() == 1
    })
    .await;
    // Yield to the owned task's egress admission before cancelling its waiter.
    tokio::task::yield_now().await;
    caller.abort();
    let _ = caller.await;
    assert_eq!(
        session.active_leases(),
        1,
        "caller drop must not cancel owned request lease"
    );
    gate.add_permits(3); // unrelated send, RP, source notification
    assert!(blocker.complete().await.result.is_ok());
    let unrelated = receive(&mut received).await;
    assert!(matches!(
        decode_apdu(unrelated.apdu).unwrap(),
        Apdu::UnconfirmedRequest(_)
    ));
    let request = receive(&mut received).await;
    let (invoke, rp) = read_request(&request);
    let mut encoded = BytesMut::new();
    encode_apdu(&mut encoded, &ack(invoke, &rp)).unwrap();
    peer.send_apdu(&encoded, &source_mac, false, NetworkPriority::Normal)
        .await
        .unwrap();
    let (record, _) = notification(&receive(&mut received).await, false);
    assert_eq!(record.invoke_id, Some(invoke));
    assert_eq!(record.result, None);
    session.stop().await.unwrap();
    peer.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn source_recipient_full_egress_fails_one_sibling_after_commit_without_retry() {
    let source_mac = encode_bip_mac([127, 0, 0, 1], 30001);
    let peer_mac = encode_bip_mac([127, 0, 0, 1], 30002);
    let (transport, remote) = LoopbackTransport::pair(source_mac.to_vec(), peer_mac.to_vec());
    let entered = Arc::new(Notify::new());
    let gate = Arc::new(Semaphore::new(0));
    let mut db = database(false);
    db.get_mut(&oid(ObjectType::DEVICE, 123))
        .unwrap()
        .device_authority_internal()
        .unwrap()
        .provision_audit_recipient(BACnetRecipient::Device(oid(ObjectType::DEVICE, 999)))
        .unwrap();
    let mut session = Node::builder(Prebuilt::new(gated(
        transport,
        entered.clone(),
        gate.clone(),
    )))
    .queue_capacity(1)
    .device(crate::DeviceIdentity::new(123, 42).unwrap())
    .database(db)
    .server(read_only_server())
    .source_audit_reporter(selected())
    .build()
    .await
    .unwrap();
    session.source_audit_bindings.push((
        oid(ObjectType::DEVICE, 999),
        "127.0.0.1:30002".parse().unwrap(),
    ));
    let mut peer = NetworkLayer::new(remote);
    let mut received = peer.start().await.unwrap();
    session.start().await.unwrap();
    unclocked(&session).await;
    let blocker = session
        .egress
        .as_ref()
        .unwrap()
        .admit_apdu(
            vec![0x10, 8],
            bacnet_endpoint_core::endpoint_ingress::EndpointApduDestination::Direct {
                destination_mac: MacAddr::from_slice(&peer_mac),
            },
            false,
            NetworkPriority::Normal,
            Vec::new(),
            None,
        )
        .unwrap();
    timeout(WAIT, entered.notified()).await.unwrap();
    let next = BACnetRecipient::Address(bacnet_types::constructed::BACnetAddress {
        network_number: 0,
        mac_address: MacAddr::from_slice(&peer_mac),
    });
    let mut bytes = BytesMut::new();
    bacnet_encoding::constructed::encode_recipient(&mut bytes, &next).unwrap();
    {
        let mut db = session.database.as_ref().unwrap().write().await;
        db.get_mut(&oid(ObjectType::DEVICE, 123))
            .unwrap()
            .write_property(
                PropertyIdentifier::AUDIT_NOTIFICATION_RECIPIENT,
                None,
                PropertyValue::ApplicationData(bytes.to_vec()),
                None,
            )
            .unwrap();
        assert_eq!(db.reserve_event_sequence_number().number(), 1);
    }
    // The first postcommit attempt queues; the second encounters the bounded
    // queue while the unrelated transport operation is deliberately held.
    eventually(WAIT, "Reliability is COMMUNICATION_FAILURE", async || {
        reliability(&session).await == Reliability::COMMUNICATION_FAILURE.to_raw()
    })
    .await;
    gate.add_permits(2);
    blocker.complete().await.result.unwrap();
    let probe = receive(&mut received).await;
    assert!(matches!(
        decode_apdu(probe.apdu).unwrap(),
        Apdu::UnconfirmedRequest(_)
    ));
    let (record, _) = notification(&receive(&mut received).await, false);
    assert_eq!(record.operation, AuditOperation::WRITE);
    assert_eq!(record.target_value, Some(bytes.to_vec()));
    tokio::task::yield_now().await;
    let db = session.database.as_ref().unwrap().read().await;
    assert_eq!(
        db.get(&oid(ObjectType::DEVICE, 123))
            .unwrap()
            .read_property(PropertyIdentifier::AUDIT_NOTIFICATION_RECIPIENT, None)
            .unwrap(),
        PropertyValue::ApplicationData(bytes.to_vec())
    );
    assert_eq!(
        db.get(&selected())
            .unwrap()
            .read_property(PropertyIdentifier::RELIABILITY, None)
            .unwrap(),
        PropertyValue::Enumerated(Reliability::COMMUNICATION_FAILURE.to_raw())
    );
    drop(db);
    assert!(received.try_recv().is_err());
    session.stop().await.unwrap();
    peer.stop().await.unwrap();
}

/// An I-Am queued behind a held send holds no database guard (#2199): a
/// writer finishes while it waits, and it goes out unchanged once released.
#[tokio::test(start_paused = true)]
async fn queued_i_am_holds_no_database_guard() {
    let source_mac = encode_bip_mac([127, 0, 0, 1], 30001);
    let peer_mac = encode_bip_mac([127, 0, 0, 1], 30002);
    let (transport, peer) = LoopbackTransport::pair(source_mac.to_vec(), peer_mac.to_vec());
    let entered = Arc::new(Notify::new());
    let gate = Arc::new(Semaphore::new(0));
    let identity = crate::DeviceIdentity::new(123, 42).unwrap();
    let mut session = Node::builder(Prebuilt::new(gated(
        transport,
        Arc::clone(&entered),
        Arc::clone(&gate),
    )))
    .device(identity.clone())
    .database(database(false))
    .server(read_only_server())
    .build()
    .await
    .unwrap();
    let mut peer = NetworkLayer::new(peer);
    let mut received = peer.start().await.unwrap();
    session.start().await.unwrap();
    let blocker = session
        .egress
        .as_ref()
        .unwrap()
        .admit_apdu(
            vec![0x10, 8],
            bacnet_endpoint_core::endpoint_ingress::EndpointApduDestination::Direct {
                destination_mac: peer_mac.into_iter().collect(),
            },
            false,
            NetworkPriority::Normal,
            Vec::new(),
            None,
        )
        .unwrap();
    timeout(WAIT, entered.notified()).await.unwrap();
    let db = Arc::clone(session.database.as_ref().unwrap());
    let (announced, ()) = tokio::join!(biased; session.broadcast_i_am(), async {
        // The biased join polls the I-Am first, so it now waits behind the
        // held send.
        let mut db = timeout(WAIT, db.write())
            .await
            .expect("a database write must not wait for the queued I-Am");
        db.add(Box::new(
            bacnet_objects::analog::AnalogValueObject::new(
                9,
                "Added",
                bacnet_types::enums::EngineeringUnits::NO_UNITS,
            )
            .unwrap(),
        ))
        .unwrap();
        drop(db);
        gate.add_permits(1);
    });
    announced.unwrap();
    assert!(blocker.complete().await.result.is_ok());
    assert_eq!(&receive(&mut received).await.apdu[..], [0x10, 8]);
    assert_eq!(
        receive(&mut received).await.apdu.to_vec(),
        crate::identity::encode_iam_apdu(&identity).unwrap()
    );
    session.stop().await.unwrap();
    peer.stop().await.unwrap();
}
