use super::*;
use crate::session::bus_port::bus_port;
use crate::source_audit::slots::SLOTS;

/// How long the absolute deadlines may take to reclaim every invoke ID: the
/// bound this test had before the shared helpers (#2917). The end awaited
/// is those timers' own.
const PAST_THE_DEADLINES: Duration = Duration::from_secs(4);

#[tokio::test(start_paused = true)]
async fn source_read_filters_priority_independence_and_unsupported_destinations() {
    let (peer, mut requests) = network().await;
    let (sink, mut records) = network().await;
    let mut session = session(database(false), &sink).await;
    session.start().await.unwrap();
    let client = client_of(&session);
    for (level, bits, property, reports) in [
        (AuditLevel::NONE, 1, PropertyIdentifier::OBJECT_NAME, false),
        (
            AuditLevel::AUDIT_ALL,
            2,
            PropertyIdentifier::OBJECT_NAME,
            false,
        ),
        (
            AuditLevel::AUDIT_CONFIG,
            1,
            PropertyIdentifier::PRESENT_VALUE,
            false,
        ),
        (
            AuditLevel::AUDIT_CONFIG,
            1,
            PropertyIdentifier::OBJECT_NAME,
            true,
        ),
        (
            AuditLevel::AUDIT_ALL,
            1,
            PropertyIdentifier::PRESENT_VALUE,
            true,
        ),
    ] {
        session
            .database
            .as_ref()
            .unwrap()
            .write()
            .await
            .get_mut(&selected())
            .unwrap()
            .audit_reporter_mut()
            .expect("an Audit Reporter")
            .configure(
                level,
                AuditOperationFlags::from_bits(bits).unwrap(),
                false,
                None,
                BACnetPriorityFilter::empty(),
                None,
            )
            .unwrap();
        let read = start_read(&client, peer.local_mac(), property, None);
        let request = receive(&mut requests).await;
        let (invoke, rp) = read_request(&request);
        send(&peer, &request.source_mac, ack(invoke, &rp)).await;
        assert!(read.await.unwrap().is_ok());
        if reports {
            notification(&receive(&mut records).await, false);
        } else {
            assert!(
                timeout(Duration::from_millis(20), records.recv())
                    .await
                    .is_err()
            );
        }
    }
    // Unpolled futures do not reserve leases or produce traffic.
    drop(client.read_property(
        peer.local_mac(),
        target(),
        PropertyIdentifier::PRESENT_VALUE,
        None,
    ));
    use bacnet_client::client::Station;
    for station in [
        Station::local(&[1]),
        Station::local(&encode_bip_mac([255; 4], 47808)),
        // A routed station is audited (#2371), but not the global network.
        Station::routed(peer.local_mac(), 0xFFFF, &[2]),
    ] {
        assert!(
            client
                .read_property(&station, target(), PropertyIdentifier::PRESENT_VALUE, None)
                .await
                .is_err(),
            "{station:?}"
        );
    }
    assert!(requests.try_recv().is_err());
    assert!(records.try_recv().is_err());
    assert_eq!(session.coordinator.active_count().unwrap(), 0);
    session.stop().await.unwrap();
    peer.stop().await.unwrap();
    sink.stop().await.unwrap();
}

/// 64 audited reads, a lane's share to each of 16 stations, the first the
/// peer (#2652), admitted while the database is held: each holds a slot and
/// waits for the database, with no invoke ID and nothing sent, and a 65th
/// waits for a slot. A stop then seals admission at once, waits for the
/// database itself, and ends every one of them unsent: the peer is sent
/// nothing.
#[tokio::test(start_paused = true)]
async fn source_read_whole_operation_capacity_bounds_prelease_waiters_and_stop() {
    let (peer, mut requests) = network().await;
    let (sink, _records) = network().await;
    let mut session = session(database(false), &sink).await;
    session.start().await.unwrap();
    let client = client_of(&session);
    let source = Arc::clone(session.source_audit.as_ref().unwrap());
    let database = Arc::clone(session.database.as_ref().unwrap());
    let guard = database.write().await;
    let mut tasks = Vec::new();
    for n in 0..SLOTS {
        tasks.push(start_read(
            &client,
            &filling(&peer, n),
            PropertyIdentifier::PRESENT_VALUE,
            None,
        ));
    }
    wait_until_for(WAIT, "every source operation is in use", async || {
        source.available_operations() == 0
    })
    .await;
    assert_eq!(session.coordinator.active_count().unwrap(), 0);
    // One more waits for a slot, in its caller's task (#2617).
    let waiter = start_read(
        &client,
        peer.local_mac(),
        PropertyIdentifier::PRESENT_VALUE,
        None,
    );
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(!waiter.is_finished());
    tasks.push(waiter);
    // Seal while the admitted ones wait for the DB in the session's tasks
    // (#2755): no lease or egress yet.
    let coordinator = Arc::clone(&session.coordinator);
    let stop = session.stop();
    tokio::pin!(stop);
    assert!(timeout(Duration::from_millis(10), &mut stop).await.is_err());
    assert!(source.sealed());
    drop(guard);
    stop.await.unwrap();
    for task in tasks {
        assert!(bounded_for(WAIT, task).await.unwrap().is_err());
    }
    assert!(requests.try_recv().is_err());
    assert_eq!(coordinator.active_count().unwrap(), 0);
    peer.stop().await.unwrap();
    sink.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn source_read_audit_capacity_deadline_health_and_later_recovery() {
    let (peer, mut requests) = network().await;
    let (sink, mut records) = network().await;
    let mut session = session(database(true), &sink).await;
    session.start().await.unwrap();
    let client = client_of(&session);
    let mut first_notification = None;
    for _ in 0..64 {
        let read = start_read(
            &client,
            peer.local_mac(),
            PropertyIdentifier::PRESENT_VALUE,
            None,
        );
        let request = receive(&mut requests).await;
        let (invoke, rp) = read_request(&request);
        send(&peer, &request.source_mac, ack(invoke, &rp)).await;
        assert!(read.await.unwrap().is_ok());
        let envelope = receive(&mut records).await;
        notification(&envelope, true); // withhold audit ACK
        if first_notification.is_none() {
            first_notification = Some(envelope);
        }
    }
    assert_eq!(session.coordinator.active_count().unwrap(), 64);
    let read = start_read(
        &client,
        peer.local_mac(),
        PropertyIdentifier::PRESENT_VALUE,
        None,
    );
    let request = receive(&mut requests).await;
    let (invoke, rp) = read_request(&request);
    send(&peer, &request.source_mac, ack(invoke, &rp)).await;
    assert!(
        read.await.unwrap().is_ok(),
        "delivery exhaustion cannot replace RP result"
    );
    assert_eq!(
        reliability(&session).await,
        Reliability::COMMUNICATION_FAILURE.to_raw()
    );
    assert!(
        timeout(Duration::from_millis(20), records.recv())
            .await
            .is_err()
    );
    let envelope = first_notification.unwrap();
    let (_, invoke) = notification(&envelope, true);
    send(
        &sink,
        &envelope.source_mac,
        Apdu::SimpleAck(SimpleAck {
            invoke_id: invoke.unwrap(),
            service_choice: ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION,
        }),
    )
    .await;
    wait_until_for(WAIT, "63 invoke IDs are active", async || {
        session.coordinator.active_count().unwrap() == 63
    })
    .await;
    assert_eq!(
        reliability(&session).await,
        Reliability::COMMUNICATION_FAILURE.to_raw(),
        "earlier success cannot erase later overload"
    );
    // Absolute deadlines reclaim all shared IDs without audit retries or backlog.
    wait_until_for(
        PAST_THE_DEADLINES,
        "the deadlines to reclaim every ID",
        async || session.coordinator.active_count().unwrap() == 0,
    )
    .await;
    assert!(records.try_recv().is_err());
    let read = start_read(
        &client,
        peer.local_mac(),
        PropertyIdentifier::PRESENT_VALUE,
        None,
    );
    let request = receive(&mut requests).await;
    let (invoke, rp) = read_request(&request);
    send(&peer, &request.source_mac, ack(invoke, &rp)).await;
    assert!(read.await.unwrap().is_ok());
    let envelope = receive(&mut records).await;
    let (_, invoke) = notification(&envelope, true);
    send(
        &sink,
        &envelope.source_mac,
        Apdu::SimpleAck(SimpleAck {
            invoke_id: invoke.unwrap(),
            service_choice: ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION,
        }),
    )
    .await;
    wait_until_for(WAIT, "Reliability is NO_FAULT_DETECTED", async || {
        reliability(&session).await == Reliability::NO_FAULT_DETECTED.to_raw()
    })
    .await;
    session.stop().await.unwrap();
    peer.stop().await.unwrap();
    sink.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn source_read_stop_and_drop_cancel_owned_work_with_held_client_clones() {
    let (peer, mut requests) = network().await;
    let (sink, mut records) = network().await;
    for stop in [true, false] {
        let mut session = session(database(true), &sink).await;
        session.client_config.requests = session
            .client_config
            .requests
            .with_apdu_timeout(std::time::Duration::from_secs(60));
        session.start().await.unwrap();
        let client = client_of(&session);
        let weak_db = Arc::downgrade(session.database.as_ref().unwrap());
        let coordinator = Arc::clone(&session.coordinator);
        let pending = start_read(
            &client,
            peer.local_mac(),
            PropertyIdentifier::PRESENT_VALUE,
            None,
        );
        let request = receive(&mut requests).await;
        let (invoke, rp) = read_request(&request);
        if stop {
            session.stop().await.unwrap();
        }
        drop(session);
        assert!(bounded_for(WAIT, pending).await.unwrap().is_err());
        send(&peer, &request.source_mac, ack(invoke, &rp)).await;
        assert!(
            client
                .read_property(
                    peer.local_mac(),
                    target(),
                    PropertyIdentifier::PRESENT_VALUE,
                    None
                )
                .await
                .is_err()
        );
        wait_until_for(
            WAIT,
            "invoke IDs are free and the database is dropped",
            async || coordinator.active_count().unwrap() == 0 && weak_db.upgrade().is_none(),
        )
        .await;
        assert!(records.try_recv().is_err());
    }
    peer.stop().await.unwrap();
    sink.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn source_read_and_target_reporting_remain_independent() {
    use bacnet_server::server::{AuditReportersConfig, BACnetServer, DeviceBinding};
    use bacnet_types::enums::EngineeringUnits;
    let (sink, mut records) = network().await;
    let mut db = crate::DeviceIdentity::new(456, 42)
        .unwrap()
        .build_database()
        .unwrap();
    db.add(Box::new(
        bacnet_objects::analog::AnalogValueObject::new(
            7,
            "Target",
            EngineeringUnits::SQUARE_METERS,
        )
        .unwrap(),
    ))
    .unwrap();
    let mut reporter = AuditReporterObject::new(1, "Target Reporter").unwrap();
    reporter
        .audit_reporter_mut()
        .expect("an Audit Reporter")
        .configure(
            AuditLevel::AUDIT_ALL,
            AuditOperationFlags::from_bits(1).unwrap(),
            false,
            None,
            BACnetPriorityFilter::all(),
            None,
        )
        .unwrap();
    db.add(Box::new(reporter)).unwrap();
    db.get_mut(&oid(ObjectType::DEVICE, 456))
        .unwrap()
        .device_authority_internal()
        .unwrap()
        .provision_audit_recipient(bacnet_types::constructed::BACnetRecipient::Device(oid(
            ObjectType::DEVICE,
            999,
        )))
        .unwrap();
    let mut target_server = BACnetServer::generic_builder()
        .device(bacnet_objects::DeviceIdentity::new(456, 42).unwrap())
        .transport(bus_port())
        .database(db)
        .audit_reporters(AuditReportersConfig {
            reporters: vec![selected()],
        })
        .device_binding(
            DeviceBinding::local(oid(ObjectType::DEVICE, 999), sink.local_mac()).unwrap(),
        )
        .unwrap()
        .build()
        .await
        .unwrap();
    let mut session = session(database(false), &sink).await;
    session.start().await.unwrap();
    let client = client_of(&session);
    assert!(
        client
            .read_property(
                target_server.local_mac(),
                target(),
                PropertyIdentifier::PRESENT_VALUE,
                None
            )
            .await
            .is_ok()
    );
    let (first, _) = notification(&receive(&mut records).await, false);
    let (second, _) = notification(&receive(&mut records).await, false);
    let (source, target_record) = if first.source_timestamp.is_some() {
        (first, second)
    } else {
        (second, first)
    };
    assert!(source.target_timestamp.is_none());
    assert!(target_record.target_timestamp.is_some());
    assert_eq!(source.invoke_id, target_record.invoke_id);
    assert_eq!(source.target_object, target_record.target_object);
    assert!(matches!(source.target_device, BACnetRecipient::Address(_)));
    assert_eq!(
        target_record.target_device,
        BACnetRecipient::Device(oid(ObjectType::DEVICE, 456))
    );
    assert_eq!(source.result, None);
    assert_eq!(target_record.result, None);
    session.stop().await.unwrap();
    target_server.stop().await.unwrap();
    sink.stop().await.unwrap();
}
