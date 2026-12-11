use super::super::queued::gated;
use super::*;
use crate::Node;
use bacnet_transport::link::Prebuilt;
use bacnet_transport::loopback::LoopbackTransport;
use tokio::sync::{Notify, Semaphore};
/// An audited write whose caller goes away while it waits in the egress
/// queue is still sent and recorded: the session's task owns it.
#[tokio::test(start_paused = true)]
async fn source_write_queued_egress_is_owned_before_caller_cancellation() {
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
    .database(write_database(false))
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
    let caller = start_write(&client, &peer_mac, PropertyIdentifier::PRESENT_VALUE, None);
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
    let (invoke, rp) = write_request(&request);
    let mut encoded = BytesMut::new();
    encode_apdu(&mut encoded, &write_ack(invoke, &rp)).unwrap();
    peer.send_apdu(&encoded, &source_mac, false, NetworkPriority::Normal)
        .await
        .unwrap();
    let (record, _) = notification(&receive(&mut received).await, false);
    assert_eq!(record.invoke_id, Some(invoke));
    assert_eq!(record.result, None);
    session.stop().await.unwrap();
    peer.stop().await.unwrap();
}

/// With no source Audit a write is its caller's alone: when the caller
/// goes away its request, queued or in the link's hands, doesn't reach the
/// peer, and its lease is held as any dropped request's is (#3037), until
/// the node stops.
#[tokio::test(start_paused = true)]
async fn endpoint_write_unreported_cancel_retracts_queued_and_in_progress_sends() {
    for queued in [true, false] {
        let source_mac = encode_bip_mac([127, 0, 0, 1], 30001);
        let peer_mac = encode_bip_mac([127, 0, 0, 1], 30002);
        let (transport, peer) = LoopbackTransport::pair(source_mac.to_vec(), peer_mac.to_vec());
        let entered = Arc::new(Notify::new());
        let gate = Arc::new(Semaphore::new(0));
        let mut session = Node::builder(Prebuilt::new(gated(
            transport,
            entered.clone(),
            gate.clone(),
        )))
        .silent_client()
        .build()
        .await
        .unwrap();
        let mut peer = NetworkLayer::new(peer);
        let mut received = peer.start().await.unwrap();
        session.start().await.unwrap();
        let destination = bacnet_endpoint_core::endpoint_ingress::EndpointApduDestination::Direct {
            destination_mac: MacAddr::from_slice(&peer_mac),
        };
        if queued {
            // A genuine fire-and-forget marker survives dropping its completion.
            let blocker = session
                .egress
                .as_ref()
                .unwrap()
                .admit_apdu(
                    vec![0x10, 8],
                    destination.clone(),
                    false,
                    NetworkPriority::Normal,
                    Vec::new(),
                    None,
                )
                .unwrap();
            timeout(WAIT, entered.notified()).await.unwrap();
            drop(blocker);
        }
        let client = client_of(&session);
        let task = start_write(&client, &peer_mac, PropertyIdentifier::PRESENT_VALUE, None);
        eventually(WAIT, "the request holds its lease", async || {
            session.active_leases() == 1
        })
        .await;
        if !queued {
            timeout(WAIT, entered.notified()).await.unwrap();
        } else {
            tokio::task::yield_now().await;
        }
        task.abort();
        let _ = task.await;
        eventually(WAIT, "the request's lease is held", async || {
            session.coordinator().held_count() == 1
        })
        .await;
        assert_eq!(session.active_leases(), 1);
        // Flush with an owned completion so absence is not a scheduling guess.
        let marker = session
            .egress
            .as_ref()
            .unwrap()
            .admit_apdu(
                vec![0x10, 8],
                destination,
                false,
                NetworkPriority::Normal,
                Vec::new(),
                None,
            )
            .unwrap();
        gate.add_permits(3);
        timeout(WAIT, marker.complete())
            .await
            .unwrap()
            .result
            .unwrap();
        let expected = if queued { 2 } else { 1 };
        for _ in 0..expected {
            let envelope = receive(&mut received).await;
            assert!(
                matches!(
                    decode_apdu(envelope.apdu).unwrap(),
                    Apdu::UnconfirmedRequest(_)
                ),
                "canceled WP must not reach peer"
            );
        }
        assert!(
            received.try_recv().is_err(),
            "only explicit markers may remain"
        );
        session.stop().await.unwrap();
        assert_eq!(session.active_leases(), 0, "the node's stop ends the hold");
        peer.stop().await.unwrap();
    }
}
