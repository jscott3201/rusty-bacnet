//! What the two roles of a node on a router's application port share
//! (#3191), beside `router_application_node.rs`: each network asks the
//! router's Device and is answered there, a broadcast reaches each role
//! once, each role's request keeps an invoke ID of its own past 60 seconds,
//! a node without a Device, and either side stopping first.

use std::time::Duration;

use bacnet_client::client::{BACnetClient, Broadcast, Station};
use bacnet_encoding::apdu::{Apdu, SimpleAck, decode_apdu, encode_apdu};
use bacnet_endpoint::Node;
use bacnet_endpoint::link::Prebuilt;
use bacnet_network::layer::{ApduReceiver, NetworkLayer};
use bacnet_network::router::{BACnetRouter, RouterApplicationPort, RouterOptions, RouterPort};
use bacnet_npdu::NetworkPriority;
use bacnet_server::server::BACnetServer;
use bacnet_services::cov::SubscribeCOVRequest;
use bacnet_services::read_property::{ReadPropertyACK, ReadPropertyRequest};
use bacnet_test_support::{bounded, wait_until};
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_types::enums::{ConfirmedServiceChoice, PropertyIdentifier};
use bacnet_types::error::{Error, Lifecycle};
use bacnet_types::primitives::PropertyValue;
use bacnet_types::request_settings::RequestSettings;
use bytes::BytesMut;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::sleep;

use crate::router_application_node::{
    all_of, device, event_notification, found, hosted, link, name, sensor, serve,
};

/// The node's device instance.
pub(crate) const NODE: u32 = 100;
/// The device on network 2, where there is one.
const REMOTE: u32 = 4321;
/// The router's MAC on each network, and the one station's there.
const ROUTER: [[u8; 1]; 2] = [[1], [2]];
const STATIONS: [[u8; 1]; 2] = [[7], [5]];
/// Past the 60 seconds the port's two shares once allowed a request.
const LATE: Duration = Duration::from_secs(75);

type Sent = UnboundedReceiver<Vec<u8>>;

/// A router between networks 1 and 2: it, its application port, each
/// network's station end, and what the router sends on each network.
async fn router() -> (
    BACnetRouter,
    RouterApplicationPort,
    [LoopbackTransport; 2],
    [Sent; 2],
) {
    let end = |at: usize| LoopbackTransport::pair(ROUTER[at].to_vec(), STATIONS[at].to_vec());
    let ((near, first), (far, second)) = (end(0), end(1));
    let ((near, on_1, _), (far, on_2, _)) = (link(near), link(far));
    let ports = vec![RouterPort::new(near, 1), RouterPort::new(far, 2)];
    let started = BACnetRouter::start(ports, RouterOptions::new())
        .await
        .unwrap();
    let (router, port, _) = started.into_application_port();
    let mut sent = [on_1, on_2];
    // Let the router's start-up announcements go by.
    sleep(Duration::from_millis(100)).await;
    sent.iter_mut().for_each(|sent| drop(drain(sent)));
    (router, port, [first, second], sent)
}

/// Everything sent since the last look.
fn drain(sent: &mut Sent) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| sent.try_recv().ok()).collect()
}

/// The frames of `sent` that carry an I-Am of the node's.
fn i_ams(sent: &mut Sent) -> usize {
    let i_am = |npdu: &Vec<u8>| npdu.windows(3).any(|octets| octets == [0x10, 0x00, 0xC4]);
    drain(sent).iter().filter(|npdu| i_am(npdu)).count()
}

/// A node with Device [`NODE`], which takes APDUs of 128 octets, on `port`.
async fn node(
    port: RouterApplicationPort,
    requests: RequestSettings,
) -> Node<RouterApplicationPort> {
    let (identity, database) = hosted(NODE, 128);
    Node::builder(Prebuilt::new(port))
        .device(identity)
        .database(database)
        .server(BACnetServer::generic_builder())
        .requests(requests)
        .start()
        .await
        .unwrap()
}

async fn client(transport: LoopbackTransport) -> BACnetClient<LoopbackTransport> {
    BACnetClient::generic_builder()
        .transport(transport)
        .max_apdu_length(128)
        .build()
        .await
        .unwrap()
}

/// The router's Device is asked from each network at the router's address
/// there, and answers on that network alone: a plain read, a reply in
/// segments, and a write that comes in segments.
#[tokio::test(start_paused = true)]
async fn each_network_is_answered_there() {
    let (mut router, port, [first, second], mut sent) = router().await;
    let mut node = node(port, RequestSettings::new()).await;
    let clients = [client(first).await, client(second).await];
    for (at, client) in clients.iter().enumerate() {
        client.who_is(Broadcast::Local, None).await.unwrap();
        let seen = found(client, NODE).await;
        assert_eq!(seen.mac_address.as_slice(), ROUTER[at]);
        assert_eq!(seen.source_network, None, "the router's own, not routed");
        // Past the node's own window for a repeated Who-Is.
        sleep(Duration::from_secs(30)).await;
        sent.iter_mut().for_each(|sent| drop(drain(sent)));

        let to = client.resolve_device(NODE).await.unwrap();
        let object_name = PropertyIdentifier::OBJECT_NAME;
        let read = client.read_property(&to, sensor(), object_name, None).await;
        assert_eq!(
            name(&read.unwrap().property_value),
            PropertyValue::CharacterString(format!("Sensor {NODE}"))
        );
        let whole = client.read_property_multiple(&to, all_of(NODE)).await;
        assert!(!whole.unwrap().list_of_read_access_results.is_empty());
        // A character string of 300 octets: three segments of 128.
        let text = format!("{:x<300}", format!("From network {}, ", at + 1));
        let mut value = BytesMut::new();
        bacnet_encoding::primitives::encode_property_value(
            &mut value,
            &PropertyValue::CharacterString(text.clone()),
        )
        .unwrap();
        let description = PropertyIdentifier::DESCRIPTION;
        client
            .write_property(&to, sensor(), description, None, value.to_vec(), None)
            .await
            .unwrap();
        let read = client.read_property(&to, sensor(), description, None).await;
        assert_eq!(
            name(&read.unwrap().property_value),
            PropertyValue::CharacterString(text)
        );

        // Segments of a Complex-ACK, and Segment-ACKs of the server's.
        let answers = drain(&mut sent[at]);
        let of_type = |kind: u8| answers.iter().filter(|npdu| npdu[2] >> 4 == kind).count();
        assert!(of_type(3) > 3, "{answers:?}");
        assert!(of_type(4) > 0, "{answers:?}");
        assert!(answers.iter().all(|npdu| npdu[1] & 0x20 == 0), "no DNET");
        let elsewhere = drain(&mut sent[1 - at]);
        assert!(elsewhere.is_empty(), "network {}: {elsewhere:?}", 2 - at);
    }
    for client in &clients {
        client.stop().await.unwrap();
    }
    node.stop().await.unwrap();
    router.stop().await.unwrap();
}

/// A broadcast from either network reaches each role once, and is answered
/// once; the node's own leaves once on each network and doesn't come back.
#[tokio::test(start_paused = true)]
async fn a_broadcast_reaches_each_role_once() {
    let (mut router, port, [first, second], mut sent) = router().await;
    let mut node = node(port, RequestSettings::new()).await;
    let clients = [client(first).await, client(second).await];
    let heard = |node: &Node<RouterApplicationPort>| {
        let (client, server) = (node.client_seat_counters(), node.server_seat_counters());
        (client.apdus, server.apdus)
    };
    let own = node.client().unwrap();
    sleep(Duration::from_secs(1)).await;
    for (at, client) in clients.iter().enumerate() {
        for scope in [Broadcast::Local, Broadcast::Global] {
            let before = heard(&node);
            sent.iter_mut().for_each(|sent| drop(drain(sent)));
            client.who_is(scope, None).await.unwrap();
            // Past the node's own window for a repeated Who-Is.
            sleep(Duration::from_secs(30)).await;
            let after = heard(&node);
            assert_eq!(
                (after.0 - before.0, after.1 - before.1),
                (1, 1),
                "{scope:?} from network {}",
                at + 1
            );
            assert_eq!(i_ams(&mut sent[at]), 1, "{scope:?}");
        }
    }
    let before = heard(&node);
    sent.iter_mut().for_each(|sent| drop(drain(sent)));
    own.who_is(Broadcast::Global, None).await.unwrap();
    sleep(Duration::from_secs(30)).await;
    assert_eq!(heard(&node), before);
    for sent in &mut sent {
        assert_eq!(drain(sent).len(), 1);
    }
    for client in &clients {
        client.stop().await.unwrap();
    }
    node.stop().await.unwrap();
    router.stop().await.unwrap();
}

/// The station on network 2, as raw APDUs.
struct RawStation {
    network: NetworkLayer<LoopbackTransport>,
    apdus: ApduReceiver,
}

impl RawStation {
    async fn new(link: LoopbackTransport) -> Self {
        let mut network = NetworkLayer::new(link);
        let apdus = network.start().await.unwrap();
        Self { network, apdus }
    }

    async fn send(&self, apdu: &Apdu, expecting_reply: bool) {
        let mut encoded = BytesMut::new();
        encode_apdu(&mut encoded, apdu).unwrap();
        self.network
            .send_apdu(
                &encoded,
                &ROUTER[1],
                expecting_reply,
                NetworkPriority::Normal,
            )
            .await
            .unwrap();
    }

    /// The next APDU, from the router's own address on this network.
    async fn next(&mut self) -> Apdu {
        let received = bounded(self.apdus.recv()).await.expect("open");
        assert_eq!(received.source_mac.as_slice(), ROUTER[1]);
        assert!(received.source_network.is_none());
        decode_apdu(received.apdu).unwrap()
    }
}

/// Both roles have a request open to one station: the server's confirmed
/// COV notification and the client's read. Their invoke IDs differ, so the
/// station's answers, the client's first and both 75 seconds late, each
/// complete the request of the role that asked, and neither is sent again.
#[tokio::test(start_paused = true)]
async fn late_answers_reach_the_role_that_asked() {
    let (mut router, port, [_quiet, second], _sent) = router().await;
    let patient = RequestSettings::new().with_apdu_timeout(Duration::from_secs(90));
    let mut node = node(port, patient).await;
    let client = node.client().unwrap();
    let mut station = RawStation::new(second).await;

    let mut subscribe = BytesMut::new();
    SubscribeCOVRequest {
        subscriber_process_identifier: 1,
        monitored_object_identifier: sensor(),
        issue_confirmed_notifications: Some(true),
        lifetime: Some(3600),
    }
    .encode(&mut subscribe)
    .unwrap();
    let request = bacnet_encoding::apdu::ConfirmedRequest {
        segmented: false,
        more_follows: false,
        segmented_response_accepted: false,
        max_segments: None,
        max_apdu_length: 480,
        invoke_id: 200,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: ConfirmedServiceChoice::SUBSCRIBE_COV,
        service_request: subscribe.freeze(),
    };
    station.send(&Apdu::ConfirmedRequest(request), true).await;
    let mut notification = None;
    let mut subscribed = false;
    while notification.is_none() || !subscribed {
        match station.next().await {
            Apdu::SimpleAck(ack) => subscribed = ack.invoke_id == 200,
            Apdu::ConfirmedRequest(request) => notification = Some(request),
            other => panic!("unexpected {other:?}"),
        }
    }
    let notification = notification.unwrap();
    assert_eq!(
        notification.service_choice,
        ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION
    );

    let read = tokio::spawn(async move {
        let to = Station::routed(&[0xEE], 2, &STATIONS[1]);
        let object_name = PropertyIdentifier::OBJECT_NAME;
        client.read_property(&to, sensor(), object_name, None).await
    });
    let Apdu::ConfirmedRequest(asked) = station.next().await else {
        panic!("the client's read");
    };
    assert_eq!(asked.service_choice, ConfirmedServiceChoice::READ_PROPERTY);
    assert_ne!(asked.invoke_id, notification.invoke_id);
    assert_eq!(node.active_leases(), 2);

    sleep(LATE).await;
    assert!(station.apdus.try_recv().is_err(), "nothing is sent again");
    let wanted = ReadPropertyRequest::decode(&asked.service_request).unwrap();
    let mut service = BytesMut::new();
    ReadPropertyACK {
        object_identifier: wanted.object_identifier,
        property_identifier: wanted.property_identifier,
        property_array_index: None,
        // "Late", a character string of five octets with its character set.
        property_value: vec![0x75, 5, 0, b'L', b'a', b't', b'e'],
    }
    .encode(&mut service)
    .unwrap();
    let ack = bacnet_encoding::apdu::ComplexAck {
        segmented: false,
        more_follows: false,
        invoke_id: asked.invoke_id,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: ConfirmedServiceChoice::READ_PROPERTY,
        service_ack: service.freeze(),
    };
    station.send(&Apdu::ComplexAck(ack), false).await;
    let read = bounded(read).await.unwrap().unwrap();
    assert_eq!(
        name(&read.property_value),
        PropertyValue::CharacterString("Late".into())
    );
    assert_eq!(node.active_leases(), 1, "the notification's");
    let ack = SimpleAck {
        invoke_id: notification.invoke_id,
        service_choice: notification.service_choice,
    };
    station.send(&Apdu::SimpleAck(ack), false).await;
    wait_until("the notification is acknowledged", async || {
        node.active_leases() == 0
    })
    .await;
    sleep(Duration::from_secs(600)).await;
    assert!(station.apdus.try_recv().is_err(), "nothing is sent again");

    node.stop().await.unwrap();
    router.stop().await.unwrap();
}

/// Without a Device the node is on no network: it answers no Who-Is from
/// either one. Its client asks through the router's table, and answers an
/// event notification itself, as a client alone on the port does.
#[tokio::test(start_paused = true)]
async fn a_silent_node_and_a_client_alone_answer_no_who_is() {
    for with_node in [true, false] {
        let (mut router, port, [first, second], mut sent) = router().await;
        let (mut silent, own) = if with_node {
            let node = Node::builder(Prebuilt::new(port)).silent_client();
            let node = node.start().await.unwrap();
            let own = node.client().unwrap();
            (Some(node), own)
        } else {
            let alone = BACnetClient::generic_builder().transport(port);
            (None, alone.build().await.unwrap())
        };
        let asker = client(first).await;
        let mut server = serve(second, REMOTE).await;
        asker.who_is(Broadcast::Local, None).await.unwrap();
        sleep(Duration::from_secs(30)).await;
        let answers = drain(&mut sent[0]);
        assert!(answers.is_empty(), "{answers:?}");

        let to = Station::routed(&[0xEE], 2, &STATIONS[1]);
        let object_name = PropertyIdentifier::OBJECT_NAME;
        let read = own.read_property(&to, device(REMOTE), object_name, None);
        assert_eq!(
            name(&read.await.unwrap().property_value),
            PropertyValue::CharacterString(format!("Device {REMOTE}"))
        );

        let mut events = own.event_notifications();
        let acknowledged = asker
            .confirmed_request(
                &ROUTER[0],
                ConfirmedServiceChoice::CONFIRMED_EVENT_NOTIFICATION,
                &event_notification(5),
            )
            .await
            .unwrap();
        assert!(acknowledged.is_empty(), "a Simple-ACK");
        let heard = bounded(events.recv()).await.unwrap();
        assert_eq!(heard.notification.process_identifier, 5);

        asker.stop().await.unwrap();
        server.stop().await.unwrap();
        if let Some(node) = &mut silent {
            node.stop().await.unwrap();
        }
        router.stop().await.unwrap();
    }
}

/// The router stops first: the node's sends then fail at once as closed,
/// not as a link's failure, and its own stop still ends cleanly.
#[tokio::test(start_paused = true)]
async fn the_router_stops_before_its_node() {
    let (mut router, port, _links, _sent) = router().await;
    let mut node = node(port, RequestSettings::new()).await;
    let client = node.client().unwrap();
    router.stop().await.unwrap();
    let started = tokio::time::Instant::now();
    let sent = client.who_is(Broadcast::Global, None).await;
    assert!(
        matches!(sent, Err(Error::State(Lifecycle::Closed, _))),
        "{sent:?}"
    );
    let to = Station::routed(&[0xEE], 2, &STATIONS[1]);
    let object_name = PropertyIdentifier::OBJECT_NAME;
    let read = client.read_property(&to, sensor(), object_name, None).await;
    assert!(
        matches!(read, Err(Error::State(Lifecycle::Closed, _))),
        "{read:?}"
    );
    assert_eq!(
        started.elapsed(),
        Duration::ZERO,
        "no timeout is waited for"
    );
    bounded(node.stop()).await.unwrap();
}

/// The node stops first: the router routes on between its networks, and
/// nothing answers for its Device any more.
#[tokio::test(start_paused = true)]
async fn the_node_stops_before_its_router() {
    let (mut router, port, [first, second], mut sent) = router().await;
    let mut node = node(port, RequestSettings::new()).await;
    let asker = client(first).await;
    let mut server = serve(second, REMOTE).await;
    asker.who_is(Broadcast::Local, None).await.unwrap();
    found(&asker, NODE).await;
    node.stop().await.unwrap();
    drop(node);
    sleep(Duration::from_secs(30)).await;
    drain(&mut sent[0]);

    asker.who_is(Broadcast::Local, None).await.unwrap();
    sleep(Duration::from_secs(30)).await;
    assert_eq!(i_ams(&mut sent[0]), 0);
    let to = Station::routed(&ROUTER[0], 2, &STATIONS[1]);
    let object_name = PropertyIdentifier::OBJECT_NAME;
    let read = asker.read_property(&to, device(REMOTE), object_name, None);
    assert_eq!(
        name(&read.await.unwrap().property_value),
        PropertyValue::CharacterString(format!("Device {REMOTE}"))
    );
    asker.stop().await.unwrap();
    server.stop().await.unwrap();
    router.stop().await.unwrap();
}
