//! A node on a `BACnetRouter`'s own application port (#3191): one port,
//! and on it the router's Device and a client beside it. The site, on
//! in-process loopback links:
//!
//! - network 1 holds a `BACnetClient` as station 7;
//! - network 2 holds a `BACnetServer` as station 5;
//! - the router hosts the node, device 100, with its client.
//!
//! Each client reads the other side's server, a segmented reply each way,
//! each finds the other side's server by Who-Is, and each server's
//! confirmed COV notification is acknowledged once, which shows each
//! answer reached the role that asked. The port follows a router port's
//! NPDU limit (#2070). `router_application_node_roles.rs` has what the two
//! roles share: broadcasts, invoke IDs, long timeouts and the stops.

use bacnet_test_support::{bounded, wait_until};
use std::time::Duration;

use bacnet_client::client::{BACnetClient, Broadcast, Station};
use bacnet_encoding::constructed::encode_event_notification;
use bacnet_endpoint::Node;
use bacnet_endpoint::link::Prebuilt;
use bacnet_network::router::{BACnetRouter, RouterApplicationPort, RouterOptions, RouterPort};
use bacnet_npdu::NpduLimits;
use bacnet_objects::DeviceIdentity;
use bacnet_objects::analog::AnalogInputObject;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::device::{DeviceConfig, DeviceObject};
use bacnet_server::server::BACnetServer;
use bacnet_services::alarm_event::EventNotificationRequest;
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::port::TransportPort;
use bacnet_transport::test_transport::{SendMode, TestTransport};
use bacnet_types::constructed::{PropertyReference, ReadAccessSpecification};
use bacnet_types::enums::{
    EngineeringUnits, EventState, EventType, NotifyType, ObjectType, PropertyIdentifier,
    Segmentation,
};
use bacnet_types::primitives::{BACnetTimeStamp, ObjectIdentifier, PropertyValue};
use tokio::sync::{mpsc, watch};
use tokio::time::sleep;

/// The router's own device instance.
const HOSTED: u32 = 100;
/// The server on network 2.
const REMOTE: u32 = 4321;
const STATION: u8 = 5;
const REMOTE_CLIENT: u8 = 7;
/// The router's MAC on network 1.
const ROUTER_ON_1: u8 = 1;
/// The clients' advertised APDU limit: a whole Device object needs several
/// segments.
const SMALL_APDU: u16 = 128;

/// A loopback link end that reports what it sends, and whose NPDU limit
/// the test sets through the returned sender.
pub(crate) fn link(
    link: LoopbackTransport,
) -> (
    TestTransport,
    mpsc::UnboundedReceiver<Vec<u8>>,
    watch::Sender<NpduLimits>,
) {
    let (sent, rx) = mpsc::unbounded_channel();
    let limits = watch::Sender::new(NpduLimits::STANDARD);
    let (current, changes) = (limits.clone(), limits.subscribe());
    let transport = TestTransport::builder()
        .inner(link)
        .unicast(SendMode::Forward)
        .broadcast(SendMode::Forward)
        .on_max_npdu(move || *current.borrow())
        .max_npdu_changes(changes)
        .on_send(move |frame| {
            let _ = sent.send(frame.npdu.to_vec());
            async { Ok(()) }
        })
        .build();
    (transport, rx, limits)
}

struct Site {
    router: BACnetRouter,
    node: Node<RouterApplicationPort>,
    /// The node's client.
    client: BACnetClient<RouterApplicationPort>,
    remote_server: BACnetServer<LoopbackTransport>,
    remote_client: BACnetClient<LoopbackTransport>,
    /// What the router sends on network 1, toward the remote client.
    to_client: mpsc::UnboundedReceiver<Vec<u8>>,
    /// What the router sends on network 2, toward the remote server.
    to_station: mpsc::UnboundedReceiver<Vec<u8>>,
    /// Network 2's NPDU limit, as its link end reports it.
    station_limits: watch::Sender<NpduLimits>,
}

async fn site() -> Site {
    site_with(SMALL_APDU).await
}

/// The site, with the router's node advertising `node_max_apdu`.
async fn site_with(node_max_apdu: u16) -> Site {
    let (near, far_client) = LoopbackTransport::pair(vec![ROUTER_ON_1], vec![REMOTE_CLIENT]);
    let (far, station) = LoopbackTransport::pair(vec![2], vec![STATION]);
    let (near, to_client, _) = link(near);
    let (far, to_station, station_limits) = link(far);
    let started = BACnetRouter::start(
        vec![RouterPort::new(near, 1), RouterPort::new(far, 2)],
        RouterOptions::new().track_admission(),
    )
    .await
    .unwrap();
    let (router, port, _) = started.into_application_port();
    let (identity, database) = hosted(HOSTED, node_max_apdu);
    let node = Node::builder(Prebuilt::new(port))
        .device(identity)
        .database(database)
        .server(BACnetServer::generic_builder())
        .start()
        .await
        .unwrap();
    let client = node.client().unwrap();
    let remote_server = serve(station, REMOTE).await;
    let remote_client = BACnetClient::generic_builder()
        .transport(far_client)
        .max_apdu_length(SMALL_APDU)
        .build()
        .await
        .unwrap();
    let mut site = Site {
        router,
        node,
        client,
        remote_server,
        remote_client,
        to_client,
        to_station,
        station_limits,
    };
    // Let the router's start-up announcements go by.
    sleep(Duration::from_millis(100)).await;
    while site.to_client.try_recv().is_ok() {}
    while site.to_station.try_recv().is_ok() {}
    site
}

impl Site {
    async fn stop(mut self) {
        self.remote_client.stop().await.unwrap();
        self.node.stop().await.unwrap();
        self.remote_server.stop().await.unwrap();
        self.router.stop().await.unwrap();
    }
}

/// Device `instance`, which takes APDUs of `max_apdu` octets, and its
/// objects: itself and a sensor.
pub(crate) fn hosted(instance: u32, max_apdu: u16) -> (DeviceIdentity, ObjectDatabase) {
    let identity = DeviceIdentity::new(instance, 0)
        .unwrap()
        .with_segmentation(Segmentation::SEGMENTED_BOTH)
        .with_max_apdu(max_apdu)
        .unwrap();
    let mut db = ObjectDatabase::new();
    db.add(Box::new(
        DeviceObject::new(DeviceConfig {
            identity: identity.clone().with_name(format!("Device {instance}")),
            ..DeviceConfig::default()
        })
        .unwrap(),
    ))
    .unwrap();
    db.add(Box::new(
        AnalogInputObject::new(3, format!("Sensor {instance}"), EngineeringUnits::PERCENT).unwrap(),
    ))
    .unwrap();
    (identity, db)
}

pub(crate) async fn serve<T: TransportPort + 'static>(
    transport: T,
    instance: u32,
) -> BACnetServer<T> {
    let (identity, db) = hosted(instance, 1476);
    BACnetServer::generic_builder()
        .device(identity)
        .database(db)
        .transport(transport)
        .build()
        .await
        .unwrap()
}

pub(crate) fn sensor() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 3).unwrap()
}

pub(crate) fn device(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::DEVICE, instance).unwrap()
}

pub(crate) fn name(encoded: &[u8]) -> PropertyValue {
    bacnet_encoding::primitives::decode_application_value(encoded, 0)
        .unwrap()
        .0
}

pub(crate) fn all_of(instance: u32) -> Vec<ReadAccessSpecification> {
    vec![ReadAccessSpecification {
        object_identifier: device(instance),
        list_of_property_references: vec![PropertyReference {
            property_identifier: PropertyIdentifier::ALL,
            property_array_index: None,
        }],
    }]
}

/// An event notification of device 900's, for `process`.
pub(crate) fn event_notification(process: u32) -> Vec<u8> {
    let mut request = bytes::BytesMut::new();
    let notification = EventNotificationRequest {
        process_identifier: process,
        initiating_device_identifier: device(900),
        event_object_identifier: sensor(),
        timestamp: BACnetTimeStamp::SequenceNumber(31),
        notification_class: 3,
        priority: 90,
        event_type: EventType::CHANGE_OF_STATE,
        message_text: Some("door open".into()),
        notify_type: NotifyType::EVENT,
        ack_required: false,
        from_state: EventState::NORMAL,
        to_state: EventState::OFFNORMAL,
        event_values: None,
    };
    encode_event_notification(&notification, &mut request).unwrap();
    request.to_vec()
}

/// The node's client reads the server on network 2, and the client on
/// network 1 reads the router's Device at the router's MAC there.
#[tokio::test(start_paused = true)]
async fn each_client_reads_the_other_sides_server() {
    let site = site().await;
    let remote = site
        .client
        .read_property(
            &Station::routed(&[0xEE], 2, &[STATION]),
            sensor(),
            PropertyIdentifier::OBJECT_NAME,
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        name(&remote.property_value),
        PropertyValue::CharacterString(format!("Sensor {REMOTE}"))
    );
    let hosted = site
        .remote_client
        .read_property(
            &[ROUTER_ON_1],
            sensor(),
            PropertyIdentifier::OBJECT_NAME,
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        name(&hosted.property_value),
        PropertyValue::CharacterString(format!("Sensor {HOSTED}"))
    );
    // Both at once.
    let station = Station::routed(&[0xEE], 2, &[STATION]);
    let (remote, hosted) = tokio::join!(
        site.client.read_property(
            &station,
            device(REMOTE),
            PropertyIdentifier::OBJECT_NAME,
            None,
        ),
        site.remote_client.read_property(
            &[ROUTER_ON_1],
            device(HOSTED),
            PropertyIdentifier::OBJECT_NAME,
            None,
        )
    );
    assert_eq!(
        name(&remote.unwrap().property_value),
        PropertyValue::CharacterString(format!("Device {REMOTE}"))
    );
    assert_eq!(
        name(&hosted.unwrap().property_value),
        PropertyValue::CharacterString(format!("Device {HOSTED}"))
    );
    site.stop().await;
}

/// A whole Device object, segmented each way: the remote server's reply to
/// the node's client, acknowledged by the client's TSM, and the node's
/// reply to the remote client, whose Segment-ACKs reach its server.
#[tokio::test(start_paused = true)]
async fn a_segmented_reply_each_way() {
    let mut site = site().await;
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    found(&site.client, REMOTE).await;
    while site.to_station.try_recv().is_ok() {}
    let ack = site
        .client
        .read_property_multiple(
            &site.client.resolve_device(REMOTE).await.unwrap(),
            all_of(REMOTE),
        )
        .await
        .unwrap();
    assert!(
        !ack.list_of_read_access_results[0]
            .list_of_results
            .is_empty()
    );
    let sent: Vec<Vec<u8>> = std::iter::from_fn(|| site.to_station.try_recv().ok()).collect();
    let segment_acks = sent.iter().filter(|npdu| npdu[2] >> 4 == 4).count();
    assert!(segment_acks >= 2, "{segment_acks} Segment-ACKs in {sent:?}");

    while site.to_client.try_recv().is_ok() {}
    let ack = site
        .remote_client
        .read_property_multiple(&[ROUTER_ON_1], all_of(HOSTED))
        .await
        .unwrap();
    assert!(
        !ack.list_of_read_access_results[0]
            .list_of_results
            .is_empty()
    );
    // The node's segments, Complex-ACKs with more to follow.
    let sent: Vec<Vec<u8>> = std::iter::from_fn(|| site.to_client.try_recv().ok()).collect();
    let segments = sent
        .iter()
        .filter(|npdu| npdu[2] >> 4 == 3 && npdu[2] & 0x08 != 0)
        .count();
    assert!(segments >= 3, "{segments} segments in {sent:?}");
    site.stop().await;
}

/// Who-Is from each client finds the server on the other side, while the
/// router hosts its own.
#[tokio::test(start_paused = true)]
async fn who_is_finds_servers_on_both_sides() {
    let site = site().await;
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    let remote = found(&site.client, REMOTE).await;
    assert_eq!(remote.source_network, Some(2));
    assert_eq!(remote.source_address.as_deref(), Some(&[STATION][..]));

    site.remote_client
        .who_is(Broadcast::Global, None)
        .await
        .unwrap();
    let hosted = found(&site.remote_client, HOSTED).await;
    assert_eq!(hosted.mac_address.as_slice(), [ROUTER_ON_1]);
    assert_eq!(hosted.source_network, None, "the router's own, not routed");
    let ack = site
        .remote_client
        .read_property(
            &site.remote_client.resolve_device(HOSTED).await.unwrap(),
            sensor(),
            PropertyIdentifier::OBJECT_NAME,
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        name(&ack.property_value),
        PropertyValue::CharacterString(format!("Sensor {HOSTED}"))
    );
    site.stop().await;
}

/// Each server's confirmed COV notification reaches the other side's
/// client, and its acknowledgement comes back to the server that sent it:
/// neither server sends it again.
#[tokio::test(start_paused = true)]
async fn confirmed_notifications_are_acknowledged_to_their_sender() {
    let site = site().await;
    // The node's server notifies the remote client; the Simple-ACK must
    // reach that server, not the node's client.
    let mut heard = site.remote_client.cov_notifications();
    site.remote_client
        .subscribe_cov(&[ROUTER_ON_1], 1, sensor(), true, Some(300))
        .await
        .unwrap();
    // The node's client hears the remote server's notification, a
    // Confirmed-Request, and answers it through the saved plan.
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    found(&site.client, REMOTE).await;
    let mut routed = site.client.cov_notifications();
    site.client
        .subscribe_cov(
            &site.client.resolve_device(REMOTE).await.unwrap(),
            2,
            sensor(),
            true,
            Some(300),
        )
        .await
        .unwrap();

    // Long past every retry either server would make.
    sleep(Duration::from_secs(60)).await;
    let count = |rx: &mut tokio::sync::broadcast::Receiver<_>| {
        std::iter::from_fn(|| rx.try_recv().ok()).count()
    };
    assert_eq!(count(&mut heard), 1, "the node's, once");
    assert_eq!(count(&mut routed), 1, "the remote server's, once");
    site.stop().await;
}

/// Network 2's link falls to 501 octets after the port exists: the port
/// reports it and publishes it, to both roles, and the node's client
/// builds its next request for it.
#[tokio::test(start_paused = true)]
async fn the_port_follows_a_router_ports_limit() {
    let mut site = site_with(1476).await;
    let mut changes = site
        .client
        .transport()
        .max_npdu_changes()
        .expect("published");
    assert_eq!(*changes.borrow_and_update(), NpduLimits::STANDARD);
    assert_eq!(site.client.transport_max_apdu_length(), 1476);
    let read = async |site: &Site| {
        site.client
            .read_property(
                &Station::routed(&[0xEE], 2, &[STATION]),
                sensor(),
                PropertyIdentifier::OBJECT_NAME,
                None,
            )
            .await
            .unwrap();
    };
    read(&site).await;
    let before = site.to_station.try_recv().expect("the request");

    site.station_limits.send_replace(NpduLimits::both(501));
    bounded(changes.changed()).await.unwrap();
    assert_eq!(*changes.borrow(), NpduLimits::both(501));
    assert_eq!(site.client.transport().max_npdu(), NpduLimits::both(501));
    let server = site.node.server().unwrap().transport().expect("running");
    assert_eq!(server.max_npdu(), NpduLimits::both(501));
    assert_eq!(site.client.transport_max_apdu_length(), 480);
    // The receive capacity is a declaration, fixed when the port was made.
    assert_eq!(site.client.transport().local_receive_apdu_capacity(), 1476);

    while site.to_station.try_recv().is_ok() {}
    read(&site).await;
    let after = site.to_station.try_recv().expect("the request");
    // A Confirmed-Request; its second octet's low four bits give the
    // largest APDU the client accepts: smaller now, at most 480 (code 3).
    assert_eq!(before[2] >> 4, 0);
    assert_eq!(after[2] >> 4, 0);
    let (was, now) = (before[3] & 0x0F, after[3] & 0x0F);
    assert!(now < was && now <= 3, "{was} then {now}");
    site.stop().await;
}

/// A ConfirmedEventNotification to the router reaches both roles: the
/// server's Notification Forwarder forwards it, the client hears it, and
/// the sender gets exactly one answer, the server's.
#[tokio::test(start_paused = true)]
async fn an_event_notification_reaches_both_and_is_answered_once() {
    use bacnet_encoding::constructed::encode_event_notification_subscription_list;
    use bacnet_objects::notification_forwarder::NotificationForwarderObject;
    use bacnet_types::MacAddr;
    use bacnet_types::constructed::{
        BACnetAddress, BACnetEventNotificationSubscription, BACnetRecipient,
    };
    use bacnet_types::enums::ConfirmedServiceChoice;

    let mut site = site().await;
    let forwarder = ObjectIdentifier::new(ObjectType::NOTIFICATION_FORWARDER, 1).unwrap();
    site.node
        .server()
        .unwrap()
        .database()
        .write()
        .await
        .add(Box::new(
            NotificationForwarderObject::new(1, "Forwarder").unwrap(),
        ))
        .unwrap();
    // Forward process 5 to the remote client, station 7 on network 1.
    site.remote_client
        .write_property(
            &[ROUTER_ON_1],
            forwarder,
            PropertyIdentifier::PROCESS_IDENTIFIER_FILTER,
            None,
            vec![0x21, 0x05],
            None,
        )
        .await
        .unwrap();
    let mut subscriptions = bytes::BytesMut::new();
    encode_event_notification_subscription_list(
        &mut subscriptions,
        &[BACnetEventNotificationSubscription {
            recipient: BACnetRecipient::Address(BACnetAddress {
                network_number: 1,
                mac_address: MacAddr::from_slice(&[REMOTE_CLIENT]),
            }),
            process_identifier: 77,
            issue_confirmed_notifications: false,
            time_remaining: 300,
        }],
    )
    .unwrap();
    site.remote_client
        .write_property(
            &[ROUTER_ON_1],
            forwarder,
            PropertyIdentifier::SUBSCRIBED_RECIPIENTS,
            None,
            subscriptions.to_vec(),
            None,
        )
        .await
        .unwrap();

    let mut forwarded = site.remote_client.event_notifications();
    let mut heard = site.client.event_notifications();
    while site.to_client.try_recv().is_ok() {}
    let request = event_notification(5);
    let ack = site
        .remote_client
        .confirmed_request(
            &[ROUTER_ON_1],
            ConfirmedServiceChoice::CONFIRMED_EVENT_NOTIFICATION,
            &request,
        )
        .await
        .unwrap();
    assert!(ack.is_empty(), "a Simple-ACK");

    let copy = bounded(forwarded.recv()).await.unwrap();
    assert_eq!(copy.notification.process_identifier, 77);
    let own = bounded(heard.recv()).await.unwrap();
    assert_eq!(own.notification.process_identifier, 5);
    sleep(Duration::from_secs(30)).await;
    // On network 1: one Simple-ACK for ConfirmedEventNotification (service
    // 2), whoever else wrote there.
    let answers = std::iter::from_fn(|| site.to_client.try_recv().ok())
        .filter(|npdu| {
            npdu.get(2..)
                .is_some_and(|apdu| apdu[0] >> 4 == 2 && apdu.get(2) == Some(&2))
        })
        .count();
    assert_eq!(answers, 1);
    site.stop().await;
}

/// Wait for a Who-Is answer from `instance`.
pub(crate) async fn found<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    instance: u32,
) -> bacnet_client::discovery::DiscoveredDevice {
    let mut found = None;
    wait_until("the I-Am to arrive", async || {
        found = client.get_device(instance).await.unwrap();
        found.is_some()
    })
    .await;
    found.unwrap()
}

/// A router's application port refuses a unicast with no DNET, so on it a
/// Notification Class recipient with network 0 and a MAC is a link address
/// that names no one station. A Recipient_List holding one is refused with
/// PROPERTY / VALUE_OUT_OF_RANGE when it is written, whole or through
/// AddListElement, which names the element, and the list stays as it was
/// (#3291); an Address naming one of the router's networks,
/// and a Device recipient, are accepted.
#[tokio::test(start_paused = true)]
async fn a_notification_class_link_address_recipient_is_refused_on_a_routers_port() {
    use bacnet_encoding::constructed::encode_destination_list;
    use bacnet_objects::notification_class::NotificationClass;
    use bacnet_types::MacAddr;
    use bacnet_types::bitstring::{DaysOfWeek, EventTransitionBits};
    use bacnet_types::constructed::{BACnetAddress, BACnetDestination, BACnetRecipient};
    use bacnet_types::enums::{ErrorClass, ErrorCode};
    use bacnet_types::error::{Error, ErrorDetail, RemoteError};
    use bacnet_types::primitives::Time;

    fn destination(recipient: BACnetRecipient) -> BACnetDestination {
        BACnetDestination {
            valid_days: DaysOfWeek::all(),
            from_time: Time {
                hour: 0,
                minute: 0,
                second: 0,
                hundredths: 0,
            },
            to_time: Time {
                hour: 23,
                minute: 59,
                second: 59,
                hundredths: 99,
            },
            recipient,
            process_identifier: 1,
            issue_confirmed_notifications: false,
            transitions: EventTransitionBits::all(),
        }
    }
    fn address(network: u16, mac: &[u8]) -> BACnetRecipient {
        BACnetRecipient::Address(BACnetAddress {
            network_number: network,
            mac_address: MacAddr::from_slice(mac),
        })
    }
    fn listed(destinations: &[BACnetDestination]) -> Vec<u8> {
        let mut buf = bytes::BytesMut::new();
        encode_destination_list(&mut buf, destinations).unwrap();
        buf.to_vec()
    }

    let site = site().await;
    let class = ObjectIdentifier::new(ObjectType::NOTIFICATION_CLASS, 0).unwrap();
    let mut nc = NotificationClass::new(0, "Alarms").unwrap();
    nc.add_destination(destination(address(1, &[REMOTE_CLIENT])))
        .unwrap();
    site.node
        .server()
        .unwrap()
        .database()
        .write()
        .await
        .add(Box::new(nc))
        .unwrap();
    let stored = async |site: &Site| {
        let db = site.node.server().unwrap().database().read().await;
        db.get(&class)
            .unwrap()
            .read_property(PropertyIdentifier::RECIPIENT_LIST, None)
            .unwrap()
    };
    let before = stored(&site).await;

    // One of the router's networks, and a Device: accepted below.
    let good = [
        destination(address(1, &[REMOTE_CLIENT])),
        destination(BACnetRecipient::Device(device(REMOTE))),
    ];
    // A link address: network 0 with a MAC.
    let link = destination(address(0, &[REMOTE_CLIENT]));
    let error = site
        .remote_client
        .write_property(
            &[ROUTER_ON_1],
            class,
            PropertyIdentifier::RECIPIENT_LIST,
            None,
            listed(std::slice::from_ref(&link)),
            None,
        )
        .await;
    assert!(
        matches!(
            error,
            Err(Error::Remote(RemoteError::Error {
                class: ErrorClass::PROPERTY,
                code: ErrorCode::VALUE_OUT_OF_RANGE,
            }))
        ),
        "{error:?}"
    );
    assert_eq!(stored(&site).await, before);
    let error = site
        .remote_client
        .add_list_element(
            &[ROUTER_ON_1],
            class,
            PropertyIdentifier::RECIPIENT_LIST,
            None,
            listed(&[good[0].clone(), link]),
        )
        .await;
    assert!(
        matches!(
            error,
            Err(Error::Structured {
                class: ErrorClass::PROPERTY,
                code: ErrorCode::VALUE_OUT_OF_RANGE,
                ref detail,
            }) if matches!(**detail, ErrorDetail::FirstFailedElementNumber(2))
        ),
        "{error:?}"
    );
    assert_eq!(stored(&site).await, before);

    site.remote_client
        .write_property(
            &[ROUTER_ON_1],
            class,
            PropertyIdentifier::RECIPIENT_LIST,
            None,
            listed(&good),
            None,
        )
        .await
        .unwrap();
    assert_ne!(stored(&site).await, before);
    site.stop().await;
}
