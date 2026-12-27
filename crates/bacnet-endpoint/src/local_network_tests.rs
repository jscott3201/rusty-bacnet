//! Once an endpoint node knows the number of its own network (#1403),
//! traffic it starts for a station on that network goes as local traffic: to
//! the station's MAC with no DNET. A routed read naming the number goes to its
//! DADR, and only the answer from there completes it: one relayed back with
//! this network as its SNET and the DADR as its SADR completes nothing, and
//! the node's client counts it (#2831). Another
//! network keeps its DNET, every network does while the number is unknown,
//! and answers keep the route their request arrived by. The source Audit
//! cases are in `source`.
//!
//! The capture link carries B/IP-shaped MACs: the node is `10.0.0.1`, the
//! peer `10.0.0.3`, behind router `10.0.0.9` when routed. The number is
//! learned through the node's own Network-Number-Is intake.
//!
//! The capture link is in memory, so every test runs on paused time and its
//! timeouts bound virtual time, not the host's speed (#2298).
use super::*;
use bacnet_client::client::{BACnetClient, Station};
use bacnet_encoding::apdu::{ComplexAck, ConfirmedRequest, decode_apdu, encode_apdu};
use bacnet_encoding::npdu::{Npdu, NpduAddress, decode_npdu, encode_npdu};
use bacnet_services::read_property::{ReadPropertyACK, ReadPropertyRequest};
use bacnet_test_support::{bounded_for, spin_until_for};
use bacnet_transport::bvll::encode_bip_mac;
use bacnet_transport::link::Prebuilt;
use bacnet_transport::port::{ReceivedNpdu, TransportProvenance};
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::MacAddr;
use bacnet_types::enums::{ConfirmedServiceChoice, ObjectType, PropertyIdentifier};
use bytes::{Bytes, BytesMut};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::time::{Duration, timeout};

#[path = "local_network_answer_tests.rs"]
mod answering;
#[path = "local_network_drop_tests.rs"]
mod drops;
#[path = "local_network_learning_tests.rs"]
mod learning;
#[path = "local_network_server_tests.rs"]
mod server;
#[path = "local_network_source_tests.rs"]
mod source;

/// The number of the network the node is attached to.
const THIS_NETWORK: u16 = 77;
const REMOTE_NETWORK: u16 = 5;
const SELF: u8 = 1;
const PEER: u8 = 3;
const ROUTER: u8 = 9;
const PORT: u16 = 0xBAC0;
/// Past the window the node gives the answers to its
/// What-Is-Network-Number: the longest a node may hold its answer, 10 s,
/// which outlasts the fixture's 5 s APDU timeout, the 2 s margin, and a
/// little more (#2826, #2839).
const PAST_THE_WINDOW: Duration = Duration::from_millis(12_100);
/// The router check after a window: the fixture's APDU timeout.
const THE_CHECK: Duration = Duration::from_secs(5);
/// Long enough after a question an announcement drew for the next
/// announcement to draw one at once: the longest hold, and the quiet that
/// starts the holds over.
const PAST_ANY_HOLD: Duration = Duration::from_secs(1_260);
const WHAT_IS: &[u8] = &[1, 0x80, 0x12];

fn host(last: u8) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, last), PORT)
}

fn mac(last: u8) -> MacAddr {
    MacAddr::from_slice(&encode_bip_mac([10, 0, 0, last], PORT))
}

fn oid(kind: ObjectType, instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(kind, instance).unwrap()
}

fn analog() -> ObjectIdentifier {
    oid(ObjectType::ANALOG_INPUT, 1)
}

/// How long one step of the fixture may take: the bound these tests had
/// before the shared helpers (#2917), kept rather than widened to their
/// deadline, past which the fixture's 5 s APDU timeout and router check
/// could stand in for the step awaited.
const STEP: Duration = Duration::from_secs(5);

/// One frame the node handed the link: its link MAC (empty for a link
/// broadcast), NPDU and data attributes.
struct Sent {
    link: MacAddr,
    npdu: Bytes,
    attributes: Vec<bacnet_transport::port::DataAttribute>,
}

/// A B/IP-shaped link that records every send and takes injected input. It
/// reports a NORMAL B/IP port at `SELF` and takes the Number controls; its
/// first stop fails when `fail_stop`.
fn capture(
    inbound: mpsc::Receiver<ReceivedNpdu>,
    outbound: mpsc::Sender<Sent>,
    fail_stop: bool,
) -> TestTransport {
    let fail_stop = Arc::new(AtomicBool::new(fail_stop));
    TestTransport::builder()
        .local_mac(&mac(SELF))
        .inbound(inbound)
        .number_controls()
        .normal_bip(host(SELF))
        .on_bip_broadcast_endpoint(|| Some(host(255)))
        .on_send(move |frame| {
            outbound
                .try_send(Sent {
                    link: frame.mac,
                    npdu: frame.npdu,
                    attributes: frame.attributes,
                })
                .expect("bounded send observation");
            async { Ok(()) }
        })
        .on_stop(move || {
            let failing = fail_stop.swap(false, Ordering::SeqCst);
            async move {
                if failing {
                    Err(Error::Transport(std::io::Error::other(
                        "injected capture stop failure",
                    )))
                } else {
                    Ok(())
                }
            }
        })
        .build()
}

/// Where a frame went: its link MAC and the NPDU's DNET/DADR, if any.
#[derive(Debug, PartialEq, Eq)]
struct Route {
    link: MacAddr,
    destination: Option<NpduAddress>,
}

/// Straight to `station` on this link, with no DNET.
fn local(station: u8) -> Route {
    Route {
        link: mac(station),
        destination: None,
    }
}

/// Through link MAC `link` (empty for a link broadcast) to the peer on
/// `network`.
fn routed(link: MacAddr, network: u16) -> Route {
    Route {
        link,
        destination: Some(NpduAddress {
            network,
            mac_address: mac(PEER),
        }),
    }
}

/// The peer on `network`, as a routed SNET/SADR or DNET/DADR.
fn peer_on(network: u16) -> Option<NpduAddress> {
    Some(NpduAddress {
        network,
        mac_address: mac(PEER),
    })
}

/// What a test node is (#2617 PR 5b): a silent client, or a Device that
/// also serves. They stand where a client-only node and a node of both
/// roles stood; a server-only node has no node of its own now, as every
/// node with a Device also reads, so its cases run on a Device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// No Device and no server: the node only reads.
    Silent,
    /// Device 123 with its database, serving it with the read-only server.
    Device,
}

/// Both kinds of node.
const KINDS: [Kind; 2] = [Kind::Silent, Kind::Device];

/// How a test node is built: from the fixture's link and request settings.
type Builder = crate::NodeBuilder<Prebuilt<TestTransport>>;

impl Kind {
    /// `node` made this kind.
    fn node(self, node: Builder) -> Builder {
        match self {
            Kind::Silent => node.silent_client(),
            Kind::Device => {
                let identity = crate::DeviceIdentity::new(123, 42).unwrap();
                let db = identity.build_database().unwrap();
                node.device(identity)
                    .database(db)
                    .server(crate::read_only_server())
            }
        }
    }
}

struct Endpoint {
    node: Node<TestTransport>,
    inbound: mpsc::Sender<ReceivedNpdu>,
    sent: mpsc::Receiver<Sent>,
    /// The node's client, taken at the first read.
    client: std::sync::OnceLock<Arc<BACnetClient<TestTransport>>>,
}

impl Endpoint {
    /// A node of `kind` on the capture link, not yet started.
    async fn new(kind: Kind) -> Self {
        Self::with_stop_failure(kind, false).await
    }

    async fn with_stop_failure(kind: Kind, fail_stop: bool) -> Self {
        Self::built(fail_stop, |node| kind.node(node)).await
    }

    /// The node `node` makes of a builder on the capture link with the
    /// fixture's request settings, not yet started.
    async fn built(fail_stop: bool, node: impl FnOnce(Builder) -> Builder) -> Self {
        let (inbound, input) = mpsc::channel(32);
        let (outbound, sent) = mpsc::channel(32);
        let transport = capture(input, outbound, fail_stop);
        Self::on(transport, inbound, sent, node).await
    }

    /// The node `node` makes of a builder on `transport`, which takes
    /// `inbound`'s frames and gives its sends to `sent`.
    async fn on(
        transport: TestTransport,
        inbound: mpsc::Sender<ReceivedNpdu>,
        sent: mpsc::Receiver<Sent>,
        node: impl FnOnce(Builder) -> Builder,
    ) -> Self {
        let requests = RequestSettings::new().with_apdu_timeout(Duration::from_secs(5));
        let builder = Node::builder(Prebuilt::new(transport)).requests(requests);
        Self {
            node: node(builder).build().await.unwrap(),
            inbound,
            sent,
            client: std::sync::OnceLock::new(),
        }
    }

    /// A started node of `kind` that has learned `THIS_NETWORK`, or no
    /// number at all.
    async fn started(kind: Kind, learned: bool) -> Self {
        let mut endpoint = Self::new(kind).await;
        endpoint.start(learned).await;
        endpoint
    }

    async fn start(&mut self, learned: bool) {
        bounded_for(STEP, self.node.start()).await.unwrap();
        if learned {
            self.learn(THIS_NETWORK).await;
        }
    }

    /// Teach the node `number` the way a router does (#2839), then
    /// query it: the node's answer holds the number, and it has
    /// published it.
    async fn learn(&mut self, number: u16) {
        self.learn_to_the_check(number).await;
        self.learn_from_the_check(number, THE_CHECK + Duration::from_millis(100))
            .await;
    }

    /// The first part of learning `number`: the router announces it, which
    /// only has the node ask; the router's answer comes in the window
    /// that question opens; and when the window has closed the node
    /// asks which router routes to `number`. It holds no new number yet.
    async fn learn_to_the_check(&mut self, number: u16) {
        let asked = self.node.egress.as_ref().unwrap();
        if asked.local_network_number().asked() {
            tokio::time::sleep(PAST_ANY_HOLD).await;
        }
        let [high, low] = number.to_be_bytes();
        let announcement = [1, 0x80, 0x13, high, low, 0];
        for _ in 0..2 {
            self.deliver(mac(ROUTER), Bytes::copy_from_slice(&announcement), true)
                .await;
        }
        let question = self.next().await;
        assert!(question.link.is_empty(), "the question is broadcast");
        assert_eq!(question.npdu.as_ref(), WHAT_IS);
        tokio::time::sleep(PAST_THE_WINDOW).await;
        let check = self.next().await;
        assert!(check.link.is_empty(), "the router query is broadcast");
        assert_eq!(check.npdu.as_ref(), [1, 0x80, 0x00, high, low]);
    }

    /// The rest of learning `number`, `wait` after the router query went:
    /// no router answered, so the node took the number, and gives it
    /// when asked.
    async fn learn_from_the_check(&mut self, number: u16, wait: Duration) {
        tokio::time::sleep(wait).await;
        let [high, low] = number.to_be_bytes();
        self.deliver(mac(PEER), Bytes::from_static(WHAT_IS), false)
            .await;
        let answer = self.next().await;
        assert!(answer.link.is_empty(), "Network-Number-Is is broadcast");
        assert_eq!(answer.npdu.as_ref(), [1, 0x80, 0x13, high, low, 0]);
    }

    async fn deliver(&self, link: MacAddr, npdu: Bytes, group: bool) {
        self.inbound
            .send(ReceivedNpdu {
                npdu,
                source_mac: link,
                link_layer_group: group,
                data_attributes: Vec::new(),
                provenance: TransportProvenance::unverified(),
                direct_response: None,
                reply_tx: None,
            })
            .await
            .unwrap();
    }

    /// Hand the node `apdu` from link MAC `link`, with `source` as its
    /// SNET/SADR when relayed by a router.
    async fn deliver_apdu(&self, apdu: Apdu, link: MacAddr, source: Option<NpduAddress>) {
        let mut payload = BytesMut::new();
        encode_apdu(&mut payload, &apdu).unwrap();
        let mut npdu = BytesMut::new();
        encode_npdu(
            &mut npdu,
            &Npdu {
                source,
                payload: payload.freeze(),
                ..Npdu::default()
            },
        )
        .unwrap();
        self.deliver(link, npdu.freeze(), false).await;
    }

    async fn next(&mut self) -> Sent {
        bounded_for(STEP, self.sent.recv())
            .await
            .expect("capture link open")
    }

    /// Start a ReadProperty of the peer's analog input at `station`.
    fn read(&self, station: Station) -> tokio::task::JoinHandle<Result<ReadPropertyACK, Error>> {
        let client = Arc::clone(
            self.client
                .get_or_init(|| Arc::new(self.node.client().unwrap())),
        );
        tokio::spawn(async move {
            client
                .read_property(&station, analog(), PropertyIdentifier::PRESENT_VALUE, None)
                .await
        })
    }

    /// [`read`](Self::read), sent `most` times at most whatever retries the
    /// client allows, and noting in `resent` how often it was sent again.
    fn read_so_often(
        &self,
        station: Station,
        most: u8,
        resent: &Arc<std::sync::atomic::AtomicU8>,
    ) -> tokio::task::JoinHandle<Result<ReadPropertyACK, Error>> {
        let (most, resent) = (std::num::NonZeroU8::new(most), Arc::clone(resent));
        let client = Arc::clone(
            self.client
                .get_or_init(|| Arc::new(self.node.client().unwrap())),
        );
        tokio::spawn(async move {
            let value = PropertyIdentifier::PRESENT_VALUE;
            let read = client.read_property(&station, analog(), value, None);
            bacnet_client::host::with_attempts(most, &resent, read).await
        })
    }

    /// The confirmed request the node sends next, and where it went.
    async fn request(&mut self) -> (Route, ConfirmedRequest) {
        let sent = self.next().await;
        let npdu = decode_npdu(sent.npdu).unwrap();
        let Apdu::ConfirmedRequest(request) = decode_apdu(npdu.payload).unwrap() else {
            panic!("a confirmed request")
        };
        let route = Route {
            link: sent.link,
            destination: npdu.destination,
        };
        (route, request)
    }

    /// The node's client, as the first read took it.
    fn client(&self) -> &BACnetClient<TestTransport> {
        self.client.get().expect("a read has run")
    }

    async fn stop(mut self) {
        bounded_for(STEP, self.node.stop()).await.unwrap();
    }
}

/// The ReadPropertyACK answering `request` with Unsigned `value`.
fn ack(request: &ConfirmedRequest, value: u8) -> Apdu {
    let mut service = BytesMut::new();
    ReadPropertyACK {
        object_identifier: analog(),
        property_identifier: PropertyIdentifier::PRESENT_VALUE,
        property_array_index: None,
        property_value: vec![0x21, value],
    }
    .encode(&mut service)
    .unwrap();
    Apdu::ComplexAck(ComplexAck {
        segmented: false,
        more_follows: false,
        invoke_id: request.invoke_id,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: ConfirmedServiceChoice::READ_PROPERTY,
        service_ack: service.freeze(),
    })
}

/// The peer as a station on `network`, through the router.
fn routed_read(network: u16) -> Station {
    Station::routed(&mac(ROUTER), network, &mac(PEER))
}

/// The peer as a station on this link.
fn direct_read() -> Station {
    Station::local(&mac(PEER))
}

/// A routed read naming this network goes to the peer's MAC with no DNET,
/// and only the peer's own answer completes it. One a router relays back
/// with this network as its SNET and the peer's MAC as its SADR completes
/// nothing (#2831): any station on this link could write those. The
/// node's client takes it, drops it and counts it.
#[tokio::test(start_paused = true)]
async fn routed_reads_naming_this_network_go_local_and_only_the_direct_answer_completes_them() {
    for role in KINDS {
        let mut endpoint = Endpoint::started(role, true).await;
        let read = endpoint.read(routed_read(THIS_NETWORK));
        let (route, request) = endpoint.request().await;
        assert_eq!(route, local(PEER), "{role:?}");
        endpoint
            .deliver_apdu(ack(&request, 1), mac(ROUTER), peer_on(THIS_NETWORK))
            .await;
        endpoint
            .deliver_apdu(ack(&request, 2), mac(PEER), None)
            .await;
        let answer = bounded_for(STEP, read).await.unwrap().unwrap();
        assert_eq!(answer.property_value, [0x21, 2], "{role:?}");
        assert_eq!(endpoint.node.active_leases(), 0);
        assert_eq!(endpoint.client().off_path_answer_drops(), 1, "{role:?}");
        endpoint.stop().await;
    }
}

/// No relayed answer completes a local read: one relayed from another
/// network, from another station here, for another invoke ID or naming the
/// station itself completes nothing, so the station's own answer after them
/// is the one the read returns. Only the one naming the station and the
/// read's invoke ID names an open request, and is counted.
#[tokio::test(start_paused = true)]
async fn a_relayed_answer_naming_any_network_station_or_invoke_id_completes_nothing() {
    for role in KINDS {
        let mut endpoint = Endpoint::started(role, true).await;
        let read = endpoint.read(routed_read(THIS_NETWORK));
        let (route, request) = endpoint.request().await;
        assert_eq!(route, local(PEER), "{role:?}");
        let another_station = Some(NpduAddress {
            network: THIS_NETWORK,
            mac_address: mac(4),
        });
        for (value, source) in [(5, peer_on(REMOTE_NETWORK)), (6, another_station)] {
            endpoint
                .deliver_apdu(ack(&request, value), mac(ROUTER), source)
                .await;
        }
        let mut another_invoke_id = request.clone();
        another_invoke_id.invoke_id = request.invoke_id.wrapping_add(1);
        endpoint
            .deliver_apdu(
                ack(&another_invoke_id, 7),
                mac(ROUTER),
                peer_on(THIS_NETWORK),
            )
            .await;
        endpoint
            .deliver_apdu(ack(&request, 8), mac(ROUTER), peer_on(THIS_NETWORK))
            .await;
        endpoint
            .deliver_apdu(ack(&request, 9), mac(PEER), None)
            .await;
        let answer = bounded_for(STEP, read).await.unwrap().unwrap();
        assert_eq!(answer.property_value, [0x21, 9], "{role:?}");
        assert_eq!(endpoint.node.active_leases(), 0);
        assert_eq!(endpoint.client().off_path_answer_drops(), 1, "{role:?}");
        endpoint.stop().await;
    }
}

/// While the number is unknown nothing changes: an answer relayed with SNET
/// 77 is not from the MAC a direct read went to, so only that MAC's own
/// answer completes it.
#[tokio::test(start_paused = true)]
async fn with_the_number_unknown_a_relayed_answer_leaves_a_direct_read_open() {
    for role in KINDS {
        let mut endpoint = Endpoint::started(role, false).await;
        let read = endpoint.read(direct_read());
        let (route, request) = endpoint.request().await;
        assert_eq!(route, local(PEER), "{role:?}");
        endpoint
            .deliver_apdu(ack(&request, 1), mac(ROUTER), peer_on(THIS_NETWORK))
            .await;
        endpoint
            .deliver_apdu(ack(&request, 2), mac(PEER), None)
            .await;
        let answer = bounded_for(STEP, read).await.unwrap().unwrap();
        assert_eq!(answer.property_value, [0x21, 2], "{role:?}");
        assert_eq!(endpoint.node.active_leases(), 0);
        endpoint.stop().await;
    }
}

/// A read routed to this network while its number was unknown goes through
/// the router with the DNET and keeps that routed key. When the number is
/// learned before the answer comes back, the answer the router relays with
/// this network as its SNET still completes it, as it would have before.
/// That answer is checked as any routed answer is (#2831): the same answer
/// from another station on this link is dropped and counted first.
#[tokio::test(start_paused = true)]
async fn a_read_routed_before_the_number_was_learned_completes_on_its_relayed_answer() {
    for role in KINDS {
        let mut endpoint = Endpoint::started(role, false).await;
        // The read goes out as the router check is about to end.
        endpoint.learn_to_the_check(THIS_NETWORK).await;
        tokio::time::sleep(THE_CHECK - Duration::from_millis(300)).await;
        let read = endpoint.read(routed_read(THIS_NETWORK));
        let (route, request) = endpoint.request().await;
        assert_eq!(route, routed(mac(ROUTER), THIS_NETWORK), "{role:?}");
        endpoint
            .learn_from_the_check(THIS_NETWORK, Duration::from_millis(300))
            .await;
        endpoint
            .deliver_apdu(ack(&request, 8), mac(4), peer_on(THIS_NETWORK))
            .await;
        endpoint
            .deliver_apdu(ack(&request, 9), mac(ROUTER), peer_on(THIS_NETWORK))
            .await;
        let answer = bounded_for(STEP, read).await.unwrap().unwrap();
        assert_eq!(answer.property_value, [0x21, 9], "{role:?}");
        assert_eq!(endpoint.node.active_leases(), 0);
        assert_eq!(endpoint.client().off_path_answer_drops(), 1, "{role:?}");
        endpoint.stop().await;
    }
}

#[tokio::test(start_paused = true)]
async fn routed_reads_keep_their_dnet_for_another_network_or_an_unknown_number() {
    for role in KINDS {
        for learned in [true, false] {
            let mut endpoint = Endpoint::started(role, learned).await;
            // With the number known only another network is routed; while it
            // is unknown, this network is routed by its number as well.
            let network = if learned {
                REMOTE_NETWORK
            } else {
                THIS_NETWORK
            };
            let read = endpoint.read(routed_read(network));
            let (route, request) = endpoint.request().await;
            assert_eq!(
                route,
                routed(mac(ROUTER), network),
                "{role:?}, learned {learned}"
            );
            endpoint
                .deliver_apdu(ack(&request, 3), mac(ROUTER), peer_on(network))
                .await;
            let answer = bounded_for(STEP, read).await.unwrap().unwrap();
            assert_eq!(answer.property_value, [0x21, 3]);
            endpoint.stop().await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_registered_ports_configured_number_is_local_from_startup() {
    let port = oid(ObjectType::NETWORK_PORT, 2);
    let identity = crate::DeviceIdentity::new(123, 42)
        .unwrap()
        .with_bip_port(2, THIS_NETWORK.into(), *host(SELF).ip(), PORT)
        .unwrap();
    let db = identity.build_database().unwrap();
    let mut endpoint = Endpoint::built(false, |node| {
        node.device(identity)
            .database(db)
            .registered_network_port(port)
            .server(crate::read_only_server())
    })
    .await;
    // No Number control arrives: the port's number is published at startup.
    endpoint.start(false).await;
    let read = endpoint.read(routed_read(THIS_NETWORK));
    let (route, request) = endpoint.request().await;
    assert_eq!(route, local(PEER));
    endpoint
        .deliver_apdu(ack(&request, 4), mac(PEER), None)
        .await;
    assert_eq!(
        bounded_for(STEP, read)
            .await
            .unwrap()
            .unwrap()
            .property_value,
        [0x21, 4]
    );
    endpoint.stop().await;
}

#[tokio::test(start_paused = true)]
async fn answers_keep_the_route_their_request_arrived_by() {
    let mut endpoint = Endpoint::started(Kind::Device, true).await;
    let egress = endpoint.node.egress.as_ref().unwrap();
    assert_eq!(egress.local_network_number().get(), Some(THIS_NETWORK));
    let mut service = BytesMut::new();
    ReadPropertyRequest {
        object_identifier: oid(ObjectType::DEVICE, 123),
        property_identifier: PropertyIdentifier::OBJECT_IDENTIFIER,
        property_array_index: None,
    }
    .encode(&mut service);
    let request = Apdu::ConfirmedRequest(ConfirmedRequest {
        segmented: false,
        more_follows: false,
        segmented_response_accepted: false,
        max_segments: None,
        max_apdu_length: 1476,
        invoke_id: 42,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: ConfirmedServiceChoice::READ_PROPERTY,
        service_request: service.freeze(),
    });
    // A request relayed from this network by its number is answered the
    // way it came, through the router that relayed it.
    endpoint
        .deliver_apdu(request, mac(ROUTER), peer_on(THIS_NETWORK))
        .await;
    let sent = endpoint.next().await;
    let npdu = decode_npdu(sent.npdu).unwrap();
    let route = Route {
        link: sent.link,
        destination: npdu.destination,
    };
    assert_eq!(route, routed(mac(ROUTER), THIS_NETWORK));
    assert!(
        matches!(decode_apdu(npdu.payload).unwrap(), Apdu::ComplexAck(ack) if ack.invoke_id == 42)
    );
    endpoint.stop().await;
}
