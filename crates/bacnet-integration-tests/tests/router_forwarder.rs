//! A Notification Forwarder on a router (#3379, Clause 12.51): a real
//! `BACnetRouter` between networks 10 and 20, whose Port IDs are 1 and 2,
//! and on its application port a server with a forwarder, alone or on a
//! node's seat. Each network is a link double: the test puts frames on it
//! and reads what the router sent there.
//!
//! This file has the site and the loop rules for a notification heard by
//! broadcast. `router_forwarder_ports.rs` has Port_Filter,
//! `router_forwarder_recipients.rs` notifications sent to the router alone
//! and what counts as a broadcast, and `router_forwarder_chain.rs` two
//! routers in a row.

use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use bacnet_encoding::apdu::{Apdu, UnconfirmedRequest, encode_apdu};
use bacnet_encoding::npdu::{Npdu, NpduAddress, encode_npdu};
use bacnet_endpoint::Node;
use bacnet_endpoint::link::Prebuilt;
use bacnet_network::router::{BACnetRouter, RouterApplicationPort, RouterOptions, RouterPort};
use bacnet_network::router_table::PortId;
use bacnet_npdu::Mac;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::notification_forwarder::NotificationForwarderObject;
use bacnet_server::server::{BACnetServer, ServerBuilder, StartError};
use bacnet_services::alarm_event::ForwardedEventNotification;
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::{SendLog, TestTransport};
use bacnet_types::MacAddr;
use bacnet_types::bitstring::{DaysOfWeek, EventTransitionBits};
use bacnet_types::constructed::{
    BACnetAddress, BACnetDestination, BACnetPortPermission, BACnetRecipient,
};
use bacnet_types::enums::{ConfirmedServiceChoice, ObjectType, UnconfirmedServiceChoice};
use bacnet_types::primitives::{ObjectIdentifier, Time};
use bytes::{Bytes, BytesMut};
use tokio::sync::mpsc::{Sender, channel};
use tokio::time::sleep;

use crate::router_application_node::{event_notification, hosted};
use crate::router_application_node_paths::request;

/// The router's networks; their Port IDs are 1 and 2.
pub(crate) const NETWORKS: [u16; 2] = [10, 20];
/// The router's MAC on each.
pub(crate) const ROUTER: u8 = 1;
/// The station that sends the notifications, on either network.
pub(crate) const SENDER: u8 = 7;
/// The process identifier of the first recipient's copies; the next ones
/// count up.
pub(crate) const FIRST: u32 = 71;
const HOSTED: u32 = 100;

/// How the server on the router starts.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Start {
    /// Alone, on the application port.
    Server,
    /// On the seat of a node on the application port.
    Node,
}

pub(crate) const BOTH: [Start; 2] = [Start::Server, Start::Node];

pub(crate) enum Host {
    Server(Box<BACnetServer<RouterApplicationPort>>),
    Node(Box<Node<RouterApplicationPort>>),
}

impl Host {
    pub(crate) fn server(&self) -> &BACnetServer<RouterApplicationPort> {
        match self {
            Self::Server(server) => server,
            Self::Node(node) => node.server().unwrap(),
        }
    }

    async fn stop(self) {
        match self {
            Self::Server(mut server) => server.stop().await.unwrap(),
            Self::Node(mut node) => {
                node.stop().await.unwrap();
            }
        }
    }
}

/// One of the router's networks.
pub(crate) struct Link {
    network: u16,
    inbound: Sender<ReceivedNpdu>,
    sent: SendLog,
}

impl Link {
    /// Put `apdu` on the link from station `from`: a link broadcast, or to
    /// the router alone. `source` is the SNET and SADR a router adds.
    pub(crate) async fn put(
        &self,
        apdu: &Apdu,
        from: u8,
        broadcast: bool,
        source: Option<(u16, u8)>,
    ) {
        put(&self.inbound, apdu, from, broadcast, source).await;
    }

    /// The APDUs the router sent on the link since the last look, each with
    /// the MAC it went to, empty for a broadcast.
    pub(crate) fn sent(&self) -> Vec<(Vec<u8>, Apdu)> {
        let frames = self.sent.take();
        (frames.iter())
            .filter(|frame| !frame.decode_npdu().is_network_message())
            .map(|frame| (frame.mac.to_vec(), frame.apdu()))
            .collect()
    }
}

/// [`Link::put`], on the link that `inbound` feeds.
pub(crate) async fn put(
    inbound: &Sender<ReceivedNpdu>,
    apdu: &Apdu,
    from: u8,
    broadcast: bool,
    source: Option<(u16, u8)>,
) {
    let mut payload = BytesMut::new();
    encode_apdu(&mut payload, apdu).unwrap();
    let npdu = Npdu {
        expecting_reply: matches!(apdu, Apdu::ConfirmedRequest(_)),
        source: source.map(|(network, mac)| NpduAddress {
            network,
            mac_address: MacAddr::from_slice(&[mac]),
        }),
        payload: payload.freeze(),
        ..Npdu::default()
    };
    let mut frame = BytesMut::new();
    encode_npdu(&mut frame, &npdu).unwrap();
    let from = MacAddr::from_slice(&[from]);
    let frame = ReceivedNpdu::unverified(frame.freeze(), from, broadcast, vec![], None);
    inbound.send(frame).await.unwrap();
}

/// A running router, with its networks' links.
pub(crate) struct Routing {
    pub(crate) router: BACnetRouter,
    pub(crate) links: Vec<Link>,
}

/// The router, and its application port for a [`host`].
pub(crate) async fn routing() -> (Routing, RouterApplicationPort) {
    let mut links = Vec::new();
    let mut ports = Vec::new();
    for network in NETWORKS {
        let (inbound, rx) = channel(4);
        let builder = TestTransport::builder().local_mac(&[ROUTER]).inbound(rx);
        let transport = builder.build();
        links.push(Link {
            network,
            inbound,
            sent: transport.sent(),
        });
        ports.push(RouterPort::new(transport, network));
    }
    let started = BACnetRouter::start(ports, RouterOptions::new())
        .await
        .unwrap();
    let (router, port, _) = started.into_application_port();
    (Routing { router, links }, port)
}

/// Device 100 on `port`, with `forwarders`.
pub(crate) async fn host(
    start: Start,
    port: RouterApplicationPort,
    forwarders: Vec<NotificationForwarderObject>,
    server: ServerBuilder<RouterApplicationPort>,
) -> Result<Host, StartError> {
    let (identity, mut database) = hosted(HOSTED, 1476);
    for forwarder in forwarders {
        database.add(Box::new(forwarder)).unwrap();
    }
    match start {
        Start::Server => {
            let server = server.device(identity).database(database).transport(port);
            (server.build().await).map(|server| Host::Server(Box::new(server)))
        }
        Start::Node => {
            let node = Node::builder(Prebuilt::new(port)).device(identity);
            let node = node.database(database).server(server);
            (node.start().await).map(|node| Host::Node(Box::new(node)))
        }
    }
}

/// The router with a host on it.
pub(crate) struct Site {
    pub(crate) routing: Routing,
    pub(crate) host: Host,
    /// The next invoke ID [`Self::ask`] uses.
    asked: AtomicU8,
}

/// One copy of a notification the router sent.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Copied {
    /// The process identifier it carries, which names its recipient.
    pub(crate) process: u32,
    /// The network it went onto.
    pub(crate) on: u16,
    /// The MAC there, empty for a broadcast.
    pub(crate) to: Vec<u8>,
}

/// The copy for the `nth` recipient, on network `on`, to `to`.
pub(crate) fn copied(nth: u32, on: u16, to: &[u8]) -> Copied {
    Copied {
        process: FIRST + nth,
        on,
        to: to.to_vec(),
    }
}

impl Site {
    pub(crate) async fn start(start: Start, forwarder: NotificationForwarderObject) -> Self {
        Self::start_with(start, forwarder, BACnetServer::generic_builder()).await
    }

    pub(crate) async fn start_with(
        start: Start,
        forwarder: NotificationForwarderObject,
        server: ServerBuilder<RouterApplicationPort>,
    ) -> Self {
        let (routing, port) = routing().await;
        let host = host(start, port, vec![forwarder], server).await.unwrap();
        let site = Self {
            routing,
            host,
            asked: AtomicU8::new(1),
        };
        site.settle().await;
        for link in &site.routing.links {
            link.sent();
        }
        site
    }

    /// The link of `network`.
    pub(crate) fn on(&self, network: u16) -> &Link {
        let mut links = self.routing.links.iter();
        links.find(|link| link.network == network).unwrap()
    }

    /// Paused time, long past anything still on its way.
    pub(crate) async fn settle(&self) {
        sleep(Duration::from_secs(60)).await;
    }

    /// The unconfirmed copies the router sent since the last look, by
    /// recipient, when it sent nothing else.
    pub(crate) async fn copies(&self) -> Vec<Copied> {
        let (copies, others) = self.outcome().await;
        assert_eq!(others, [], "sent beside the copies");
        copies
    }

    /// Send the router alone the confirmed request `service` from
    /// [`SENDER`] on `network`: its one answer there, and the copies that
    /// went with it.
    pub(crate) async fn ask(
        &self,
        network: u16,
        service: ConfirmedServiceChoice,
        parameters: Bytes,
    ) -> (Apdu, Vec<Copied>) {
        // A new invoke ID each time, so none is a retransmission.
        let invoke_id = self.asked.fetch_add(1, Ordering::Relaxed);
        let request = request(invoke_id, service, parameters);
        self.on(network).put(&request, SENDER, false, None).await;
        let (copies, others) = self.outcome().await;
        let [(on, to, answer)] = &others[..] else {
            panic!("not one answer: {others:?}");
        };
        assert_eq!((*on, &to[..]), (network, &[SENDER][..]), "{answer:?}");
        (answer.clone(), copies)
    }

    /// What the router sent since the last look: the unconfirmed copies, by
    /// recipient, and every other APDU with its network and MAC.
    async fn outcome(&self) -> (Vec<Copied>, Vec<(u16, Vec<u8>, Apdu)>) {
        self.settle().await;
        let (mut copies, mut others) = (Vec::new(), Vec::new());
        for link in &self.routing.links {
            let on = link.network;
            for (to, apdu) in link.sent() {
                match copy_of(&apdu) {
                    Some(process) => copies.push(Copied { process, on, to }),
                    None => others.push((on, to, apdu)),
                }
            }
        }
        copies.sort();
        (copies, others)
    }

    /// Received notifications that no forwarder took.
    pub(crate) fn not_forwarded(&self) -> u64 {
        let counters = self.host.server().event_notification_counters();
        counters.received_not_forwarded
    }

    pub(crate) async fn stop(mut self) {
        self.host.stop().await;
        self.routing.router.stop().await.unwrap();
    }
}

/// The process identifier of `apdu`, when it is an unconfirmed event
/// notification.
pub(crate) fn copy_of(apdu: &Apdu) -> Option<u32> {
    let Apdu::UnconfirmedRequest(request) = apdu else {
        return None;
    };
    if request.service_choice != UnconfirmedServiceChoice::UNCONFIRMED_EVENT_NOTIFICATION {
        return None;
    }
    let copy = ForwardedEventNotification::decode(&request.service_request).unwrap();
    Some(copy.process_identifier)
}

/// Device 900's event notification, unconfirmed.
pub(crate) fn notification() -> Apdu {
    Apdu::UnconfirmedRequest(UnconfirmedRequest {
        service_choice: UnconfirmedServiceChoice::UNCONFIRMED_EVENT_NOTIFICATION,
        service_request: event_notification(3).into(),
    })
}

/// Every station of `network`, by its number.
pub(crate) fn everyone_on(network: u16) -> BACnetRecipient {
    address(network, &[])
}

/// The station at `mac` on `network`.
pub(crate) fn address(network: u16, mac: &[u8]) -> BACnetRecipient {
    BACnetRecipient::Address(BACnetAddress {
        network_number: network,
        mac_address: MacAddr::from_slice(mac),
    })
}

/// A destination that takes every transition, at any time.
pub(crate) fn destination(
    recipient: BACnetRecipient,
    process_identifier: u32,
    issue_confirmed_notifications: bool,
) -> BACnetDestination {
    let at = |hour, minute, second, hundredths| Time {
        hour,
        minute,
        second,
        hundredths,
    };
    BACnetDestination {
        valid_days: DaysOfWeek::all(),
        from_time: at(0, 0, 0, 0),
        to_time: at(23, 59, 59, 99),
        recipient,
        process_identifier,
        issue_confirmed_notifications,
        transitions: EventTransitionBits::all(),
    }
}

pub(crate) const FORWARDER: u32 = 1;

pub(crate) fn forwarder_id() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::NOTIFICATION_FORWARDER, FORWARDER).unwrap()
}

/// A forwarder that sends each of `recipients` an unconfirmed copy, the
/// first as process [`FIRST`].
pub(crate) fn forwarder(recipients: &[BACnetRecipient]) -> NotificationForwarderObject {
    let mut forwarder = NotificationForwarderObject::new(FORWARDER, "Forwarder").unwrap();
    for (recipient, process) in recipients.iter().zip(FIRST..) {
        let destination = destination(recipient.clone(), process, false);
        forwarder.add_destination(destination).unwrap();
    }
    forwarder
}

/// Port_Filter as `(Port ID, enabled)`.
pub(crate) fn ports(entries: &[(u8, bool)]) -> Vec<BACnetPortPermission> {
    (entries.iter())
        .map(|&(port_id, enabled)| BACnetPortPermission { port_id, enabled })
        .collect()
}

/// The device's database, for a look at an object.
pub(crate) async fn database(host: &Host) -> tokio::sync::RwLockReadGuard<'_, ObjectDatabase> {
    host.server().database().read().await
}

/// Heard by broadcast on one network, a notification goes to none of that
/// network's stations, by broadcast or by address, and to both kinds on the
/// other: whichever of the two it came from, and however the server
/// started.
#[tokio::test(start_paused = true)]
async fn a_broadcast_heard_on_one_network_is_forwarded_to_the_other_only() {
    for start in BOTH {
        let recipients = [
            everyone_on(10),
            address(10, &[9]),
            everyone_on(20),
            address(20, &[9]),
        ];
        let site = Site::start(start, forwarder(&recipients)).await;
        site.on(10).put(&notification(), SENDER, true, None).await;
        assert_eq!(
            site.copies().await,
            [copied(2, 20, &[]), copied(3, 20, &[9])],
            "{start:?}"
        );
        site.on(20).put(&notification(), SENDER, true, None).await;
        assert_eq!(
            site.copies().await,
            [copied(0, 10, &[]), copied(1, 10, &[9])],
            "{start:?}"
        );
        site.stop().await;
    }
}

/// A device on network 10 that repeats every notification it hears there,
/// as a second forwarder does: it hears no copy, so there is nothing to
/// repeat, and one notification makes one copy.
#[tokio::test(start_paused = true)]
async fn another_forwarder_on_the_arrival_network_hears_no_copy() {
    let site = Site::start(
        Start::Server,
        forwarder(&[everyone_on(10), everyone_on(20)]),
    )
    .await;
    site.on(10).put(&notification(), SENDER, true, None).await;
    let (mut heard, mut on_20) = (0, 0);
    for _ in 0..50 {
        for copy in site.copies().await {
            if copy.on == 10 {
                heard += 1;
                site.on(10).put(&notification(), 8, true, None).await;
            } else {
                on_20 += 1;
            }
        }
    }
    assert_eq!((heard, on_20), (0, 1));
    site.stop().await;
}

/// A notification from network 5, which lies behind a router on network 10,
/// arrives on port 1 and is judged by it: network 10's own stations heard
/// it, and the device's on network 5 may get a copy.
#[tokio::test(start_paused = true)]
async fn a_notification_from_behind_a_router_is_judged_by_the_port_it_came_in_on() {
    let recipients = [
        everyone_on(10),
        address(10, &[9]),
        everyone_on(20),
        address(5, &[0x33]),
    ];
    for start in BOTH {
        let site = Site::start(start, forwarder(&recipients)).await;
        // The router knows the way to network 5.
        let (router, via) = (&site.routing.router, Mac::from_array([SENDER]));
        let now = router.now();
        assert!(router.table().add_learned(5, PortId(0), via, now));
        // From network 5's station 0x33, through its router at SENDER.
        let source = Some((5, 0x33));
        site.on(10).put(&notification(), SENDER, true, source).await;
        assert_eq!(
            site.copies().await,
            [copied(2, 20, &[]), copied(3, 10, &[SENDER])],
            "{start:?}"
        );
        site.stop().await;

        // Port 1 takes it, whatever port 2 is set to, and nothing else does.
        // (This router has no way to network 5.)
        for (enabled, copies) in [([true, false], 1), ([false, true], 0)] {
            let mut forwarder = forwarder(&recipients);
            forwarder.set_port_filter(Some(ports(&[(1, enabled[0]), (2, enabled[1])])));
            let site = Site::start(start, forwarder).await;
            site.on(10).put(&notification(), SENDER, true, source).await;
            assert_eq!(site.copies().await.len(), copies, "{start:?} {enabled:?}");
            assert_eq!(site.not_forwarded(), u64::from(copies == 0));
            site.stop().await;
        }
    }
}

/// A recipient "local broadcast" with no network number names both of the
/// router's networks, the arrival one among them, so a received
/// notification isn't sent to it.
#[tokio::test(start_paused = true)]
async fn a_local_broadcast_without_a_number_gets_no_copy() {
    let site = Site::start(
        Start::Server,
        forwarder(&[address(0, &[]), everyone_on(20)]),
    )
    .await;
    site.on(10).put(&notification(), SENDER, true, None).await;
    assert_eq!(site.copies().await, [copied(1, 20, &[])]);
    site.on(10).put(&notification(), SENDER, false, None).await;
    assert_eq!(site.copies().await, [copied(1, 20, &[])]);
    site.stop().await;
}
