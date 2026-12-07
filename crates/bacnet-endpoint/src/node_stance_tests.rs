//! The stance a node's server takes (#2617), on the raw PDUs it answers
//! with: a node with a Device and no `server(..)` runs the standalone
//! server's defaults, which take a write and a time synchronization;
//! `server(read_only_server())` keeps the read-only stance. And what a
//! serving node answers to a confirmed COV notification while it has no
//! client.
use super::*;
use bacnet_encoding::apdu::{
    Apdu, ComplexAck, ConfirmedRequest, UnconfirmedRequest, decode_apdu, encode_apdu,
};
use bacnet_encoding::npdu::{Npdu, decode_npdu, encode_npdu};
use bacnet_services::cov::{CovNotificationRequest, SubscribeCOVRequest};
use bacnet_services::device_mgmt::TimeSynchronizationRequest;
use bacnet_services::write_property::WritePropertyRequest;
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::SendLog;
use bacnet_types::constructed::BACnetPropertyValue;
use bacnet_types::enums::{
    ConfirmedServiceChoice, ErrorClass, ErrorCode, UnconfirmedServiceChoice,
};
use bacnet_types::primitives::{Date, PropertyValue, Time};
use bytes::BytesMut;

/// `apdu` from [`PEER`], as the link hands it to the node.
fn from_peer(apdu: &Apdu, expecting_reply: bool) -> ReceivedNpdu {
    let mut payload = BytesMut::new();
    encode_apdu(&mut payload, apdu).unwrap();
    let mut npdu = BytesMut::new();
    let header = Npdu {
        expecting_reply,
        payload: payload.freeze(),
        ..Npdu::default()
    };
    encode_npdu(&mut npdu, &header).unwrap();
    wire::frame(&Wire::mac(PEER), npdu.freeze(), false)
}

/// A confirmed request of `service` from [`PEER`] under `invoke_id`.
fn confirmed(invoke_id: u8, service: ConfirmedServiceChoice, parameters: BytesMut) -> ReceivedNpdu {
    let request = ConfirmedRequest {
        segmented: false,
        more_follows: false,
        segmented_response_accepted: false,
        max_segments: None,
        max_apdu_length: 1476,
        invoke_id,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: service,
        service_request: parameters.freeze(),
    };
    from_peer(&Apdu::ConfirmedRequest(request), true)
}

/// A WriteProperty of 5.0 to AV-7's Present_Value at priority 8.
fn write(invoke_id: u8) -> ReceivedNpdu {
    let mut parameters = BytesMut::new();
    let request = WritePropertyRequest {
        object_identifier: av7(),
        property_identifier: PropertyIdentifier::PRESENT_VALUE,
        property_array_index: None,
        property_value: real(5.0),
        priority: Some(8),
    };
    request.encode(&mut parameters).unwrap();
    confirmed(
        invoke_id,
        ConfirmedServiceChoice::WRITE_PROPERTY,
        parameters,
    )
}

/// A SubscribeCOV to AV-7, unconfirmed notifications for ten minutes.
fn subscribe(invoke_id: u8) -> ReceivedNpdu {
    let mut parameters = BytesMut::new();
    let request = SubscribeCOVRequest {
        subscriber_process_identifier: 3,
        monitored_object_identifier: av7(),
        issue_confirmed_notifications: Some(false),
        lifetime: Some(600),
    };
    request.encode(&mut parameters).unwrap();
    confirmed(invoke_id, ConfirmedServiceChoice::SUBSCRIBE_COV, parameters)
}

/// A TimeSynchronization to noon on 1 January 2001.
fn time_synchronization() -> ReceivedNpdu {
    let mut parameters = BytesMut::new();
    let request = TimeSynchronizationRequest {
        date: Date {
            year: 101,
            month: 1,
            day: 1,
            day_of_week: 1,
        },
        time: Time {
            hour: 12,
            minute: 0,
            second: 0,
            hundredths: 0,
        },
    };
    request.encode(&mut parameters);
    let request = UnconfirmedRequest {
        service_choice: UnconfirmedServiceChoice::TIME_SYNCHRONIZATION,
        service_request: parameters.freeze(),
    };
    from_peer(&Apdu::UnconfirmedRequest(request), false)
}

/// A ConfirmedCOVNotification of AV-7 from Device 1002, for a subscription
/// the node never made.
fn cov_notification(invoke_id: u8) -> ReceivedNpdu {
    let mut parameters = BytesMut::new();
    let request = CovNotificationRequest {
        subscriber_process_identifier: 3,
        initiating_device_identifier: ObjectIdentifier::new(ObjectType::DEVICE, 1002).unwrap(),
        monitored_object_identifier: av7(),
        time_remaining: 60,
        list_of_values: vec![BACnetPropertyValue {
            property_identifier: PropertyIdentifier::PRESENT_VALUE,
            property_array_index: None,
            value: real(1.0),
            priority: None,
        }],
    };
    request.encode(&mut parameters).unwrap();
    let service = ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION;
    confirmed(invoke_id, service, parameters)
}

/// The node's answer to [`PEER`] under `invoke_id`, once it is sent: the
/// reply PDU as it went on the link.
async fn answer(sent: &SendLog, invoke_id: u8) -> Apdu {
    let invoke = |apdu: &Apdu| match apdu {
        Apdu::SimpleAck(ack) => Some(ack.invoke_id),
        Apdu::ComplexAck(ack) => Some(ack.invoke_id),
        Apdu::Error(error) => Some(error.invoke_id),
        Apdu::Reject(reject) => Some(reject.invoke_id),
        Apdu::Abort(abort) => Some(abort.invoke_id),
        _ => None,
    };
    let find = || {
        let peer = Wire::mac(PEER);
        let frames = sent.frames().into_iter().filter(|frame| frame.mac == peer);
        let mut apdus =
            frames.filter_map(|frame| decode_apdu(decode_npdu(frame.npdu).ok()?.payload).ok());
        apdus.find(|apdu| invoke(apdu) == Some(invoke_id))
    };
    eventually(WAIT, "the node's answer", async || find().is_some()).await;
    find().unwrap()
}

/// A started node on [`NODE`] with the [`database`], its server from
/// `server` when one is given, and its send log.
async fn node(
    wire: &Wire,
    server: Option<ServerBuilder<TestTransport>>,
) -> (Node<TestTransport>, SendLog) {
    let port = wire.port(NODE);
    let sent = port.sent();
    let mut builder = Node::builder(Prebuilt::new(port.build()))
        .device(identity())
        .database(database());
    if let Some(server) = server {
        builder = builder.server(server);
    }
    (Box::pin(builder.start()).await.unwrap(), sent)
}

/// What the node's server serves for `object`'s `property`.
async fn served(
    node: &Node<TestTransport>,
    object: ObjectIdentifier,
    property: PropertyIdentifier,
) -> PropertyValue {
    let server = node.server().unwrap();
    server.read_local(&object, property, None).await.unwrap()
}

fn simple_ack(invoke_id: u8, service_choice: ConfirmedServiceChoice) -> Apdu {
    Apdu::SimpleAck(bacnet_encoding::apdu::SimpleAck {
        invoke_id,
        service_choice,
    })
}

/// A node with a Device and no `server(..)`: a peer's WriteProperty is
/// answered with a SimpleACK and takes effect, and a TimeSynchronization
/// sets the Device's clock.
#[tokio::test(start_paused = true)]
async fn a_node_with_a_device_accepts_a_write_and_a_time_synchronization() {
    let wire = Wire::new();
    let (mut node, sent) = node(&wire, None).await;
    let pv = PropertyIdentifier::PRESENT_VALUE;
    let date = PropertyIdentifier::LOCAL_DATE;
    let before = served(&node, device_oid(), date).await;

    wire.deliver(&Wire::mac(NODE), write(7));
    let write_property = ConfirmedServiceChoice::WRITE_PROPERTY;
    assert_eq!(answer(&sent, 7).await, simple_ack(7, write_property));
    assert_eq!(served(&node, av7(), pv).await, PropertyValue::Real(5.0));

    wire.deliver(&Wire::mac(NODE), time_synchronization());
    eventually(WAIT, "the clock is set", async || {
        served(&node, device_oid(), date).await != before
    })
    .await;
    let set = Date {
        year: 101,
        month: 1,
        day: 1,
        day_of_week: 1,
    };
    assert_eq!(
        served(&node, device_oid(), date).await,
        PropertyValue::Date(set)
    );
    node.stop().await.unwrap();
}

/// `server(read_only_server())`: the write is refused with an Error PDU of
/// SERVICES / SERVICE_REQUEST_DENIED and changes nothing, a SubscribeCOV is
/// answered with a SimpleACK, and a TimeSynchronization leaves the clock
/// alone.
#[tokio::test(start_paused = true)]
async fn a_read_only_node_refuses_the_write_and_keeps_its_clock() {
    let wire = Wire::new();
    let (mut node, sent) = node(&wire, Some(read_only_server())).await;
    let pv = PropertyIdentifier::PRESENT_VALUE;
    let date = PropertyIdentifier::LOCAL_DATE;
    let before = (
        served(&node, av7(), pv).await,
        served(&node, device_oid(), date).await,
    );

    wire.deliver(&Wire::mac(NODE), write(7));
    let Apdu::Error(error) = answer(&sent, 7).await else {
        panic!("the write was not refused with an Error PDU");
    };
    assert_eq!(error.service_choice, ConfirmedServiceChoice::WRITE_PROPERTY);
    assert_eq!(error.error_class, ErrorClass::SERVICES);
    assert_eq!(error.error_code, ErrorCode::SERVICE_REQUEST_DENIED);

    wire.deliver(&Wire::mac(NODE), subscribe(8));
    let subscribe_cov = ConfirmedServiceChoice::SUBSCRIBE_COV;
    assert_eq!(answer(&sent, 8).await, simple_ack(8, subscribe_cov));

    wire.deliver(&Wire::mac(NODE), time_synchronization());
    // A request after the time synchronization, so that it was handled.
    wire.deliver(&Wire::mac(NODE), subscribe(9));
    assert_eq!(answer(&sent, 9).await, simple_ack(9, subscribe_cov));
    tokio::time::sleep(Duration::from_secs(2)).await;
    let after = (
        served(&node, av7(), pv).await,
        served(&node, device_oid(), date).await,
    );
    assert_eq!(after, before, "the write or the clock took");
    node.stop().await.unwrap();
}

/// A known gap, tracked in #3029 and awaiting a maintainer decision, not
/// intended behaviour: a serving node lists the client's services, COV
/// notifications among them (the note's §4.2), but a
/// ConfirmedCOVNotification that arrives while no client is attached goes
/// to the server, which has no handler for it. The node answers a Reject,
/// UNRECOGNIZED_SERVICE, and the notification is counted on the server's
/// seat, not the client's. The test pins what happens today, so that a
/// change of it is seen; #3029 decides what it should be.
#[tokio::test(start_paused = true)]
async fn a_serving_node_with_no_client_rejects_a_confirmed_cov_notification() {
    use bacnet_types::enums::RejectReason;
    let wire = Wire::new();
    let (mut node, sent) = node(&wire, None).await;
    wire.deliver(&Wire::mac(NODE), cov_notification(11));
    let Apdu::Reject(reject) = answer(&sent, 11).await else {
        panic!("the notification was not answered with a Reject PDU");
    };
    assert_eq!(reject.reject_reason, RejectReason::UNRECOGNIZED_SERVICE);
    let counters = node.counters();
    assert_eq!(counters.server_seat.apdus, 1, "{counters:?}");
    assert_eq!(counters.client_seat, Default::default(), "{counters:?}");
    assert_eq!(counters.classifier, Default::default(), "{counters:?}");
    node.stop().await.unwrap();
}

/// Which invoke ID the node's WriteProperty to [`PEER`] carries, once the
/// request is on the link.
async fn write_sent(sent: &SendLog) -> u8 {
    let find = || {
        let peer = Wire::mac(PEER);
        let frames = sent.frames().into_iter().filter(|frame| frame.mac == peer);
        let mut apdus =
            frames.filter_map(|frame| decode_apdu(decode_npdu(frame.npdu).ok()?.payload).ok());
        apdus.find_map(|apdu| match apdu {
            Apdu::ConfirmedRequest(request) => Some(request.invoke_id),
            _ => None,
        })
    };
    eventually(WAIT, "the node's write", async || find().is_some()).await;
    find().unwrap()
}

/// `accept_complex_ack_for_simple_services(true)`: the node's client takes
/// a Complex-ACK as the success of its WriteProperty, as some devices in
/// the field answer one. Without the setting the same answer fails the
/// write.
#[tokio::test(start_paused = true)]
async fn a_node_set_to_takes_a_complex_ack_for_a_write() {
    for accept in [true, false] {
        let wire = Wire::new();
        let port = wire.port(NODE);
        let sent = port.sent();
        let builder = Node::builder(Prebuilt::new(port.build())).device(identity());
        let builder = builder.accept_complex_ack_for_simple_services(accept);
        let mut node = Box::pin(builder.start()).await.unwrap();
        let client = node.client().unwrap();
        let write = tokio::spawn(async move {
            let to = Wire::mac(PEER);
            let pv = PropertyIdentifier::PRESENT_VALUE;
            let write = client.write_property(&to, av7(), pv, None, real(5.0), None);
            write.await
        });
        let ack = ComplexAck {
            segmented: false,
            more_follows: false,
            invoke_id: write_sent(&sent).await,
            sequence_number: None,
            proposed_window_size: None,
            service_choice: ConfirmedServiceChoice::WRITE_PROPERTY,
            service_ack: bytes::Bytes::new(),
        };
        wire.deliver(&Wire::mac(NODE), from_peer(&Apdu::ComplexAck(ack), false));
        let written = write.await.unwrap();
        match (accept, written) {
            (true, written) => written.expect("the Complex-ACK is the write's success"),
            (false, Err(Error::UnexpectedAck { complex: true, .. })) => {}
            (false, other) => panic!("a Complex-ACK for a write: {other:?}"),
        }
        node.stop().await.unwrap();
    }
}
