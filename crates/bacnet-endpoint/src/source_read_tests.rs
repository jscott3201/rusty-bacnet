use super::*;
use crate::session::bus_port::bus_port;
use bacnet_encoding::apdu::{
    AbortPdu, ComplexAck, ErrorPdu, RejectPdu, SimpleAck, decode_apdu, encode_apdu,
};
use bacnet_network::layer::NetworkLayer;
use bacnet_npdu::NetworkPriority;
use bacnet_objects::audit::AuditReporterObject;
use bacnet_server::server::__endpoint_NotificationTransactions as NotificationTransactions;
use bacnet_services::audit::AuditNotificationRequest;
use bacnet_services::read_property::{ReadPropertyACK, ReadPropertyRequest};
use bacnet_test_support::{bounded_for, wait_until_for};
use bacnet_transport::bvll::{decode_bip_mac, encode_bip_mac};
use bacnet_transport::link::Prebuilt;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::MacAddr;
use bacnet_types::bitstring::{AuditOperationFlags, BACnetPriorityFilter};
use bacnet_types::constructed::{BACnetAuditNotification, BACnetObjectSelector, BACnetRecipient};
use bacnet_types::enums::{
    AbortReason, AuditLevel, AuditOperation, ConfirmedServiceChoice, ErrorClass, ErrorCode,
    RejectReason, Reliability, UnconfirmedServiceChoice,
};
use bacnet_types::primitives::BACnetTimeStamp;
use bytes::{Bytes, BytesMut};
use std::net::{Ipv4Addr, SocketAddrV4};
use tokio::time::{Duration, timeout};

/// How long a test waits for a frame or a condition. Every test here runs
/// on paused time, over [`bus_port`] or a loopback transport, so this is
/// Tokio time, not the host's: a stalled host can't use it up, and a wait
/// that never succeeds fails after 2 s of it (#2293). A wait in a loop must
/// go through [`wait_until_for`], since a loop that only yields stops paused
/// time and its deadline never comes.
const WAIT: Duration = Duration::from_secs(2);

/// The pool the node's source Audit sends its records through: its
/// server's, as a node that reports serves. (Before #2617 PR 5b a
/// client-only session had a pool of its own.)
fn pool<T: TransportPort + 'static>(session: &Node<T>) -> &Arc<NotificationTransactions> {
    session
        .server()
        .expect("a serving node")
        .notification_pool()
}

fn oid(kind: ObjectType, instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(kind, instance).unwrap()
}
fn selected() -> ObjectIdentifier {
    oid(ObjectType::AUDIT_REPORTER, 1)
}
fn target() -> ObjectIdentifier {
    oid(ObjectType::ANALOG_VALUE, 7)
}
fn database(confirmed: bool) -> ObjectDatabase {
    database_for(&crate::DeviceIdentity::new(123, 42).unwrap(), confirmed)
}
/// [`database`] for Device `identity`.
fn database_for(identity: &crate::DeviceIdentity, confirmed: bool) -> ObjectDatabase {
    let mut db = identity.build_database().unwrap();
    let mut reporter = AuditReporterObject::new(1, "Source").unwrap();
    reporter
        .audit_reporter_mut()
        .expect("an Audit Reporter")
        .configure(
            AuditLevel::AUDIT_ALL,
            AuditOperationFlags::from_bits(1).unwrap(),
            confirmed,
            None,
            BACnetPriorityFilter::empty(),
            None,
        )
        .unwrap();
    db.add(Box::new(reporter)).unwrap();
    db
}
async fn network() -> (
    NetworkLayer<TestTransport>,
    bacnet_network::layer::ApduReceiver,
) {
    let mut network = NetworkLayer::new(bus_port());
    let receiver = network.start().await.unwrap();
    (network, receiver)
}
fn address(network: &NetworkLayer<TestTransport>) -> SocketAddrV4 {
    let (ip, port) = decode_bip_mac(network.local_mac()).unwrap();
    SocketAddrV4::new(ip.into(), port)
}
/// A built node whose source Audit Reporter is selected and bound to
/// `sink`, serving `db`.
async fn session(db: ObjectDatabase, sink: &NetworkLayer<TestTransport>) -> Node<TestTransport> {
    session_on(bus_port(), db, sink).await
}
/// [`session`] on `link`, such as a [`bus_port`] behind a test hook.
///
/// The node has the Device a source Audit Reporter needs, so it runs a full
/// server on its identity; this one lets any peer write, and decides
/// mutations, as source Audit requires. (Before #2617 a client-only session
/// reported without serving; a node with a Device always serves.)
async fn session_on(
    link: TestTransport,
    db: ObjectDatabase,
    sink: &NetworkLayer<TestTransport>,
) -> Node<TestTransport> {
    session_with(link, db, sink, allowing()).await
}
/// [`session_on`], with the node's server from `server`, which must decide
/// mutations.
async fn session_with(
    link: TestTransport,
    mut db: ObjectDatabase,
    sink: &NetworkLayer<TestTransport>,
    server: bacnet_server::server::ServerBuilder<TestTransport>,
) -> Node<TestTransport> {
    db.get_mut(&oid(ObjectType::DEVICE, 123))
        .unwrap()
        .device_authority_internal()
        .unwrap()
        .provision_audit_recipient(BACnetRecipient::Device(oid(ObjectType::DEVICE, 999)))
        .unwrap();
    let requests = RequestSettings::new()
        .with_apdu_timeout(Duration::from_millis(100))
        .with_apdu_retries(0);
    let mut session = Node::builder(Prebuilt::new(link))
        .device(crate::DeviceIdentity::new(123, 42).unwrap())
        .requests(requests)
        .database(db)
        .server(server)
        .source_audit_reporter(selected())
        .build()
        .await
        .unwrap();
    session
        .source_audit_bindings
        .push((oid(ObjectType::DEVICE, 999), address(sink)));
    session
}
/// Check a record's timestamp: the Device's date and time where the
/// node's server runs its clock (`clocked`), which the database reads
/// (#2617), and its `sequence` number on a node made [`unclocked`].
#[track_caller]
fn assert_stamp(stamp: &Option<BACnetTimeStamp>, clocked: bool, sequence: u16) {
    if clocked {
        assert!(
            matches!(stamp, Some(BACnetTimeStamp::DateTime { .. })),
            "{stamp:?}"
        );
    } else {
        assert_eq!(stamp, &Some(BACnetTimeStamp::SequenceNumber(sequence)));
    }
}
/// A server whose policy lets any peer write: it decides mutations.
fn allowing<T: TransportPort + 'static>() -> bacnet_server::server::ServerBuilder<T> {
    bacnet_server::server::BACnetServer::generic_builder().policy(
        bacnet_server::policy::FnPolicy::new()
            .inline()
            .mutation(|_| true),
    )
}

/// Takes the running node's Device clock away, so that records carry the
/// Device's event sequence numbers, as on a Device without a wall clock:
/// for the tests that tell records apart by their number. (Before #2617
/// these ran on client-only sessions, which had no server and so no clock;
/// a node with a Device runs a server, whose start installs one.)
async fn unclocked<T: TransportPort + 'static>(session: &Node<T>) {
    let mut db = session.database.as_ref().unwrap().write().await;
    db.set_clock_reader(None);
}
/// A silent client on its own [`bus_port`], with no database or source
/// Audit.
async fn bare_session() -> Node<TestTransport> {
    Node::builder(Prebuilt::new(bus_port()))
        .silent_client()
        .build()
        .await
        .unwrap()
}
async fn receive(receiver: &mut bacnet_network::layer::ApduReceiver) -> ReceivedApdu {
    bounded_for(WAIT, receiver.recv()).await.unwrap()
}
async fn send(network: &NetworkLayer<TestTransport>, mac: &[u8], pdu: Apdu) {
    let mut bytes = BytesMut::new();
    encode_apdu(&mut bytes, &pdu).unwrap();
    network
        .send_apdu(&bytes, mac, false, NetworkPriority::Normal)
        .await
        .unwrap();
}
fn ack(invoke: u8, request: &ReadPropertyRequest) -> Apdu {
    let mut service = BytesMut::new();
    ReadPropertyACK {
        object_identifier: request.object_identifier,
        property_identifier: request.property_identifier,
        property_array_index: request.property_array_index,
        property_value: vec![0x21, 42],
    }
    .encode(&mut service)
    .unwrap();
    Apdu::ComplexAck(ComplexAck {
        segmented: false,
        more_follows: false,
        invoke_id: invoke,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: ConfirmedServiceChoice::READ_PROPERTY,
        service_ack: service.freeze(),
    })
}
fn read_request(envelope: &ReceivedApdu) -> (u8, ReadPropertyRequest) {
    let Apdu::ConfirmedRequest(request) = decode_apdu(envelope.apdu.clone()).unwrap() else {
        panic!("RP request")
    };
    assert_eq!(
        request.service_choice,
        ConfirmedServiceChoice::READ_PROPERTY
    );
    (
        request.invoke_id,
        ReadPropertyRequest::decode(&request.service_request).unwrap(),
    )
}
fn notification(envelope: &ReceivedApdu, confirmed: bool) -> (BACnetAuditNotification, Option<u8>) {
    let (bytes, invoke) = match decode_apdu(envelope.apdu.clone()).unwrap() {
        Apdu::ConfirmedRequest(pdu) if confirmed => {
            assert_eq!(
                pdu.service_choice,
                ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION
            );
            (pdu.service_request, Some(pdu.invoke_id))
        }
        Apdu::UnconfirmedRequest(pdu) if !confirmed => {
            assert_eq!(
                pdu.service_choice,
                UnconfirmedServiceChoice::UNCONFIRMED_AUDIT_NOTIFICATION
            );
            (pdu.service_request, None)
        }
        other => panic!("unexpected notification {other:?}"),
    };
    let mut request = AuditNotificationRequest::decode(&bytes).unwrap();
    assert_eq!(request.notifications.len(), 1);
    (request.notifications.remove(0), invoke)
}
async fn reliability<T: TransportPort + 'static>(session: &Node<T>) -> u32 {
    let db = session.database.as_ref().unwrap().read().await;
    let PropertyValue::Enumerated(value) = db
        .get(&selected())
        .unwrap()
        .read_property(PropertyIdentifier::RELIABILITY, None)
        .unwrap()
    else {
        panic!()
    };
    value
}
/// The session's client, shared with the tasks that call it.
type Client = Arc<bacnet_client::client::BACnetClient<TestTransport>>;

/// The one client a running session gives at a time.
fn client_of(session: &Node<TestTransport>) -> Client {
    Arc::new(session.client().unwrap())
}

/// A ReadProperty of `target()`, in a task of its own.
fn start_read(
    client: &Client,
    target_mac: &[u8],
    property: PropertyIdentifier,
    index: Option<u32>,
) -> tokio::task::JoinHandle<Result<ReadPropertyACK, Error>> {
    let client = Arc::clone(client);
    let mac = target_mac.to_vec();
    tokio::spawn(async move {
        client
            .read_property(&mac[..], target(), property, index)
            .await
    })
}

/// Station `n` on the link, with no node behind it: nothing it is sent
/// is answered. Each is a source Audit lane of its own (#2652).
fn silent(n: usize) -> [u8; 6] {
    encode_bip_mac([127, 0, 0, 1], u16::try_from(n + 1).unwrap())
}

/// The station of the `n`th of the 64 requests that fill the slots, a
/// lane's share to each of 16 stations: the first is `peer`, so what
/// reaches it is seen, and the rest are [`silent`].
fn filling(peer: &NetworkLayer<TestTransport>, n: usize) -> Vec<u8> {
    match n / crate::source_audit::slots::LANE_SHARE {
        0 => peer.local_mac().to_vec(),
        lane => silent(lane).to_vec(),
    }
}

#[tokio::test(start_paused = true)]
async fn source_read_wire_fields_modes_and_result_before_delivery() {
    let (peer, mut requests) = network().await;
    let (sink, mut records) = network().await;
    for confirmed in [false, true] {
        let mut session = session(database(confirmed), &sink).await;
        session.start().await.unwrap();
        let client = client_of(&session);
        assert!(records.try_recv().is_err());
        // Reserve a competing request ID to prove record IDs are not guessed.
        let lease = session
            .coordinator
            .reserve(
                bacnet_endpoint_core::coordinator::LeaseMetadata::notification(
                    bacnet_endpoint_core::coordinator::CanonicalPeer::direct(peer.local_mac()),
                    ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION,
                ),
            )
            .unwrap();
        let read = start_read(
            &client,
            peer.local_mac(),
            PropertyIdentifier::OBJECT_NAME,
            Some(2),
        );
        let request = receive(&mut requests).await;
        let (invoke, rp) = read_request(&request);
        assert_ne!(invoke, lease.invoke_id());
        send(&peer, &request.source_mac, ack(invoke, &rp)).await;
        assert!(bounded_for(WAIT, read).await.unwrap().is_ok());
        // Confirmed audit ACK deliberately withheld until after caller result.
        let envelope = receive(&mut records).await;
        let (record, notification_invoke) = notification(&envelope, confirmed);
        assert_stamp(&record.source_timestamp, true, 0);
        assert_eq!(
            record.source_device,
            BACnetRecipient::Device(oid(ObjectType::DEVICE, 123))
        );
        let BACnetRecipient::Address(address) = record.target_device else {
            panic!("no invented target Device")
        };
        assert_eq!(address.network_number, 0);
        assert_eq!(address.mac_address.as_slice(), peer.local_mac());
        assert_eq!(record.target_object, Some(target()));
        assert_eq!(record.invoke_id, Some(invoke));
        assert_eq!(record.operation, AuditOperation::READ);
        let property = record.target_property.unwrap();
        assert_eq!(
            property.property_identifier,
            PropertyIdentifier::OBJECT_NAME
        );
        assert_eq!(property.property_array_index, Some(2));
        assert_eq!(record.result, None);
        assert!(
            record.target_timestamp.is_none()
                && record.source_object.is_none()
                && record.source_comment.is_none()
                && record.target_comment.is_none()
                && record.source_user_id.is_none()
                && record.source_user_role.is_none()
                && record.target_priority.is_none()
                && record.target_value.is_none()
                && record.current_value.is_none()
        );
        if let Some(invoke_id) = notification_invoke {
            assert_ne!(invoke_id, lease.invoke_id());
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
        session.coordinator.cancel(lease).unwrap();
        session.stop().await.unwrap();
        assert_eq!(session.coordinator.active_count().unwrap(), 0);
    }
    peer.stop().await.unwrap();
    sink.stop().await.unwrap();
}

/// With several Devices the lowest is this device (#1204): source audit starts
/// beside a higher Device and every record names the lowest.
#[tokio::test(start_paused = true)]
async fn source_read_identity_is_the_lowest_of_several_devices() {
    let (peer, mut requests) = network().await;
    let (sink, mut records) = network().await;
    let mut db = database(false);
    let mut other = crate::DeviceIdentity::new(456, 42)
        .unwrap()
        .build_database()
        .unwrap();
    db.add(
        other
            .remove(&oid(ObjectType::DEVICE, 456))
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    let mut session = session(db, &sink).await;
    session.start().await.unwrap();
    let client = client_of(&session);
    let read = start_read(
        &client,
        peer.local_mac(),
        PropertyIdentifier::OBJECT_NAME,
        None,
    );
    let request = receive(&mut requests).await;
    let (invoke, rp) = read_request(&request);
    send(&peer, &request.source_mac, ack(invoke, &rp)).await;
    assert!(bounded_for(WAIT, read).await.unwrap().is_ok());
    let (record, _) = notification(&receive(&mut records).await, false);
    assert_eq!(
        record.source_device,
        BACnetRecipient::Device(oid(ObjectType::DEVICE, 123))
    );
    session.stop().await.unwrap();
    peer.stop().await.unwrap();
    sink.stop().await.unwrap();
}

/// A peer's Error, Reject and Abort, no answer, and an answer that doesn't
/// answer the read are each recorded with their Result. No answer is
/// TIMEOUT, though the client reports it to its caller as an Abort for its
/// transaction's timeout.
#[tokio::test(start_paused = true)]
async fn source_read_peer_and_local_failure_outcomes_are_not_success() {
    let (peer, mut requests) = network().await;
    let (sink, mut records) = network().await;
    let mut session = session(database(false), &sink).await;
    session.start().await.unwrap();
    unclocked(&session).await;
    let client = client_of(&session);
    for case in 0..7 {
        let read = start_read(
            &client,
            peer.local_mac(),
            PropertyIdentifier::PRESENT_VALUE,
            None,
        );
        let envelope = receive(&mut requests).await;
        let (invoke_id, mut rp) = read_request(&envelope);
        let (reply, expected) = match case {
            0 => (
                Some(Apdu::Error(ErrorPdu {
                    invoke_id,
                    service_choice: ConfirmedServiceChoice::READ_PROPERTY,
                    error_class: ErrorClass::PROPERTY,
                    error_code: ErrorCode::UNKNOWN_PROPERTY,
                    error_data: Bytes::new(),
                })),
                (ErrorClass::PROPERTY, ErrorCode::UNKNOWN_PROPERTY),
            ),
            1 => (
                Some(Apdu::Reject(RejectPdu {
                    invoke_id,
                    reject_reason: RejectReason::INVALID_PARAMETER_DATA_TYPE,
                })),
                (
                    ErrorClass::COMMUNICATION,
                    ErrorCode::REJECT_INVALID_PARAMETER_DATA_TYPE,
                ),
            ),
            2 => (
                Some(Apdu::Abort(AbortPdu {
                    invoke_id,
                    sent_by_server: true,
                    abort_reason: AbortReason::OUT_OF_RESOURCES,
                })),
                (ErrorClass::COMMUNICATION, ErrorCode::ABORT_OUT_OF_RESOURCES),
            ),
            3 => (None, (ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT)),
            4 => {
                rp.property_array_index = Some(9);
                (
                    Some(ack(invoke_id, &rp)),
                    (ErrorClass::COMMUNICATION, ErrorCode::OTHER),
                )
            }
            5 => (
                Some(Apdu::ComplexAck(ComplexAck {
                    segmented: false,
                    more_follows: false,
                    invoke_id,
                    sequence_number: None,
                    proposed_window_size: None,
                    service_choice: ConfirmedServiceChoice::READ_PROPERTY,
                    service_ack: Bytes::from_static(&[0]),
                })),
                (ErrorClass::COMMUNICATION, ErrorCode::OTHER),
            ),
            _ => (
                Some(Apdu::Reject(RejectPdu {
                    invoke_id,
                    reject_reason: RejectReason::from_raw(200),
                })),
                (ErrorClass::COMMUNICATION, ErrorCode::REJECT_PROPRIETARY),
            ),
        };
        if let Some(reply) = reply {
            send(&peer, &envelope.source_mac, reply).await;
        }
        assert!(read.await.unwrap().is_err(), "case {case}");
        let (record, _) = notification(&receive(&mut records).await, false);
        assert_eq!(record.result, Some(expected), "case {case}");
        assert_eq!(record.invoke_id, Some(invoke_id));
        assert_eq!(
            record.source_timestamp,
            Some(BACnetTimeStamp::SequenceNumber(case))
        );
    }
    session.stop().await.unwrap();
    peer.stop().await.unwrap();
    sink.stop().await.unwrap();
}

/// A caller that goes away loses nothing: the session's task retries with
/// the same invoke ID and records the answer once.
#[tokio::test(start_paused = true)]
async fn source_read_dropped_waiter_retries_once_per_logical_request() {
    let (peer, mut requests) = network().await;
    let (sink, mut records) = network().await;
    let mut session = session(database(false), &sink).await;
    session.client_config.requests = session.client_config.requests.with_apdu_retries(1);
    session.start().await.unwrap();
    let client = client_of(&session);
    let read = start_read(
        &client,
        peer.local_mac(),
        PropertyIdentifier::PRESENT_VALUE,
        None,
    );
    let first = receive(&mut requests).await;
    let (invoke, rp) = read_request(&first);
    read.abort();
    let _ = read.await;
    let second = receive(&mut requests).await;
    assert_eq!(second.apdu, first.apdu);
    send(&peer, &second.source_mac, ack(invoke, &rp)).await;
    let (record, _) = notification(&receive(&mut records).await, false);
    assert_eq!(record.invoke_id, Some(invoke));
    assert_eq!(record.result, None);
    assert_stamp(&record.source_timestamp, true, 0);
    assert!(
        timeout(Duration::from_millis(30), records.recv())
            .await
            .is_err()
    );
    wait_until_for(WAIT, "the invoke ID is free", async || {
        session.coordinator.active_count().unwrap() == 0
    })
    .await;
    session.stop().await.unwrap();
    peer.stop().await.unwrap();
    sink.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn source_read_selector_preflight_is_atomic_and_adapter_rejects_mutation() {
    let (sink, _records) = network().await;
    for selectors in [vec![], vec![BACnetObjectSelector::None]] {
        let mut db = database(false);
        db.get_mut(&selected())
            .unwrap()
            .audit_reporter_mut()
            .expect("an Audit Reporter")
            .configure(
                AuditLevel::AUDIT_ALL,
                AuditOperationFlags::from_bits(1).unwrap(),
                false,
                Some(selectors),
                BACnetPriorityFilter::all(),
                None,
            )
            .unwrap();
        let mut session = session(db, &sink).await;
        assert!(session.start().await.is_err());
        assert_eq!(
            session.lifecycle.load(Ordering::Acquire),
            Lifecycle::Ready as u8
        );
        let db = Arc::get_mut(session.database.as_mut().unwrap())
            .unwrap()
            .get_mut();
        let object = db.get_mut(&selected()).unwrap();
        assert_eq!(
            object
                .read_property(PropertyIdentifier::AUDIT_SOURCE_REPORTER, None)
                .unwrap(),
            PropertyValue::Boolean(false)
        );
        object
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
        session.start().await.unwrap();
        {
            let mut db = session.database.as_ref().unwrap().write().await;
            let object = db.get_mut(&selected()).unwrap();
            assert!(
                object
                    .audit_reporter_mut()
                    .expect("an Audit Reporter")
                    .configure(
                        AuditLevel::NONE,
                        AuditOperationFlags::empty(),
                        true,
                        Some(vec![]),
                        BACnetPriorityFilter::empty(),
                        None
                    )
                    .is_err()
            );
            assert_eq!(
                object
                    .read_property(PropertyIdentifier::AUDIT_LEVEL, None)
                    .unwrap(),
                PropertyValue::Enumerated(AuditLevel::AUDIT_ALL.to_raw())
            );
        }
        session.stop().await.unwrap();
    }
    sink.stop().await.unwrap();
}

#[path = "source_read_lifecycle_tests.rs"]
mod lifecycle;

#[path = "source_read_queue_tests.rs"]
mod queued;

#[path = "source_read_failure_tests.rs"]
mod failures;

#[path = "source_recipient_tests.rs"]
mod recipient_changes;

#[path = "source_range_tests.rs"]
mod range;

#[path = "source_property_identity_tests.rs"]
mod property_identity;

#[path = "source_rpm_tests.rs"]
mod rpm;

#[tokio::test(start_paused = true)]
async fn source_read_ignores_remote_and_same_oid_local_value_object_policy() {
    use bacnet_objects::{analog::AnalogValueObject, audit::ObjectAuditPolicy};
    use bacnet_server::server::{BACnetServer, ServerConfig};
    use bacnet_types::enums::EngineeringUnits;
    let (sink, mut records) = network().await;
    let policy = ObjectAuditPolicy {
        level: Some(AuditLevel::NONE),
        operations: Some(AuditOperationFlags::empty()),
        ..Default::default()
    };
    let mut remote_db = crate::DeviceIdentity::new(456, 42)
        .unwrap()
        .build_database()
        .unwrap();
    let mut remote =
        AnalogValueObject::new(7, "remote", EngineeringUnits::DEGREES_CELSIUS).unwrap();
    remote.set_audit_policy(policy);
    remote_db.add(Box::new(remote)).unwrap();
    let mut remote_server = BACnetServer::start_clockless(
        ServerConfig {
            device: bacnet_objects::DeviceIdentity::new(456, 42).unwrap(),
            ..Default::default()
        },
        remote_db,
        bus_port(),
    )
    .await
    .unwrap();
    let mut db = database(false);
    let mut local =
        AnalogValueObject::new(7, "unrelated same OID", EngineeringUnits::DEGREES_CELSIUS).unwrap();
    local.set_audit_policy(policy);
    db.add(Box::new(local)).unwrap();
    let mut session = session(db, &sink).await;
    session.start().await.unwrap();
    let client = client_of(&session);
    for property in [
        PropertyIdentifier::AUDITABLE_OPERATIONS,
        PropertyIdentifier::PRESENT_VALUE,
    ] {
        let result = client
            .read_property(remote_server.local_mac(), target(), property, None)
            .await
            .unwrap();
        assert_eq!(result.property_identifier, property);
        let (record, invoke) = notification(&receive(&mut records).await, false);
        assert_eq!(invoke, None);
        assert_eq!(record.operation, AuditOperation::READ);
        assert_eq!(record.target_object, Some(target()));
        assert_eq!(
            record.target_property.unwrap().property_identifier,
            property
        );
        assert!(record.target_value.is_none() && record.current_value.is_none());
    }
    assert!(records.try_recv().is_err());
    session.stop().await.unwrap();
    remote_server.stop().await.unwrap();
    sink.stop().await.unwrap();
}

#[path = "source_delay_rejection_tests.rs"]
mod delay_rejection;

#[path = "source_write_tests.rs"]
mod write;

#[path = "source_full_client_tests.rs"]
mod full_client;

#[path = "source_reinitialize_tests.rs"]
mod reinitialize;

#[path = "source_server_tests.rs"]
mod server;

#[path = "source_link_tests.rs"]
mod links;
