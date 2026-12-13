//! [`NodeBuilder`] (#2617): what a node is by what it is given, each
//! refusal of a build with the database handed back, and a node's life
//! from build to the next node over the same objects. On the in-memory
//! link with broadcasts, under paused time.
use super::*;
use crate::session::server_seat::tests::wire::{self, Wire};
use crate::{DeviceIdentity, Node};
use bacnet_client::client::{BACnetClient, Broadcast};
use bacnet_endpoint_core::coordinator::LeaseOwner;
use bacnet_objects::analog::AnalogValueObject;
use bacnet_test_support::wait_until_for;
use bacnet_transport::link::Prebuilt;
use bacnet_transport::test_transport::{TestTransport, TestTransportHandle};
use bacnet_types::enums::EngineeringUnits;
use std::time::Duration;

/// The stances a node's server takes, on raw reply PDUs.
#[path = "node_stance_tests.rs"]
mod stance;

/// The invoke-ID pool a node's roles share, through its coordinator.
#[path = "node_lease_tests.rs"]
mod leases;

/// A node dropped midway through its client's segmented answer.
#[path = "node_segmented_drop_tests.rs"]
mod segmented_drop;

pub(super) const NODE: u8 = 1;
pub(super) const PEER: u8 = 2;
pub(super) const NODE_DEVICE: u32 = 1001;
pub(super) const WAIT: Duration = Duration::from_secs(5);

pub(super) fn identity() -> DeviceIdentity {
    DeviceIdentity::new(NODE_DEVICE, 42).unwrap()
}

pub(super) fn av7() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 7).unwrap()
}

pub(super) fn device_oid() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::DEVICE, NODE_DEVICE).unwrap()
}

/// The node's objects: its Device and AV-7.
pub(super) fn database() -> ObjectDatabase {
    let value = AnalogValueObject::new(7, "AV-7", EngineeringUnits::DEGREES_CELSIUS).unwrap();
    crate::build_database_with_extra(&identity(), vec![Box::new(value)]).unwrap()
}

/// A builder over node `n` of `wire`, and the handle that counts the
/// transport's starts.
pub(super) fn builder_at(
    wire: &Wire,
    n: u8,
) -> (NodeBuilder<Prebuilt<TestTransport>>, TestTransportHandle) {
    let port = wire.port(n);
    let handle = port.handle();
    (Node::builder(Prebuilt::new(port.build())), handle)
}

/// [`builder_at`] node [`NODE`], without the handle.
pub(super) fn builder(wire: &Wire) -> NodeBuilder<Prebuilt<TestTransport>> {
    builder_at(wire, NODE).0
}

/// A standalone client on node [`PEER`].
pub(super) async fn peer(wire: &Wire) -> BACnetClient<TestTransport> {
    BACnetClient::generic_builder()
        .transport(wire.port(PEER).build())
        .apdu_timeout_ms(1_000)
        .apdu_retries(0)
        .build()
        .await
        .unwrap()
}

pub(super) fn real(value: f32) -> Vec<u8> {
    let mut bytes = vec![0x44];
    bytes.extend_from_slice(&value.to_be_bytes());
    bytes
}

/// The invoke IDs the node's pool keeps for the client and for the server.
fn reserves<T: TransportPort + 'static>(node: &Node<T>) -> (Option<usize>, Option<usize>) {
    let room = |owner| node.coordinator().room(owner).unwrap().reserve_left;
    (room(LeaseOwner::Requester), room(LeaseOwner::Notification))
}

/// The text of a build's refusal, which must be of the configuration, and
/// the database it handed back.
async fn refusal<L: bacnet_transport::link::LinkSpec>(
    builder: NodeBuilder<L>,
) -> (String, Option<ObjectDatabase>) {
    let refused = builder.build().await.err().expect("the build is refused");
    let (error, database) = refused.into_parts();
    assert!(matches!(error, Error::InvalidConfig(_)), "{error:?}");
    (error.to_string(), database)
}

/// `device(identity)`: the node serves its Device from the start, with no
/// client asked for, and can ask. The pool keeps 128 invoke IDs for the
/// client and 64 for the server.
#[tokio::test(start_paused = true)]
async fn a_node_given_a_device_serves_it_and_can_ask() {
    let wire = Wire::new();
    let mut node = builder(&wire).device(identity()).start().await.unwrap();
    assert!(node.is_running());
    assert_eq!(node.identity().unwrap().instance(), NODE_DEVICE);
    assert!(node.server().is_some(), "a node with a Device has a server");
    assert_eq!(reserves(&node), (Some(128), Some(64)));

    // It answers a Who-Is and a read of its Device, with no client made.
    let peer = peer(&wire).await;
    peer.who_is(Broadcast::Global, None).await.unwrap();
    wait_until_for(WAIT, "the node's I-Am", async || {
        let found = peer.discovered_devices().await;
        found
            .iter()
            .any(|found| found.object_identifier == device_oid())
    })
    .await;
    let name = PropertyIdentifier::OBJECT_NAME;
    let to = Wire::mac(NODE);
    let read = peer.read_property(&to, device_oid(), name, None);
    read.await.expect("the node's server answers");

    // And it asks: its client reads from another node's server.
    let (other, _) = builder_at(&wire, 3);
    let other_identity = DeviceIdentity::new(1003, 42).unwrap();
    let mut other = other.device(other_identity).start().await.unwrap();
    let client = node.client().unwrap();
    let other_device = ObjectIdentifier::new(ObjectType::DEVICE, 1003).unwrap();
    let to = Wire::mac(3);
    let read = client.read_property(&to, other_device, name, None);
    read.await.expect("the node's client is answered");
    let counters = node.counters();
    assert!(counters.server_seat.apdus >= 2, "{counters:?}");
    assert!(counters.client_seat.apdus >= 1, "{counters:?}");

    peer.stop().await.unwrap();
    other.stop().await.unwrap();
    node.stop().await.unwrap();
}

/// `silent_client()`: no Device and no server; the node answers neither a
/// Who-Is nor a confirmed request, and sends nothing of its own accord. Its
/// client asks. The pool keeps 128 invoke IDs for the client and none for
/// a server.
#[tokio::test(start_paused = true)]
async fn a_silent_client_serves_nothing_and_asks() {
    let wire = Wire::new();
    let port = wire.port(NODE);
    let sent = port.sent();
    let silent = Node::builder(Prebuilt::new(port.build())).silent_client();
    let mut node = silent.max_apdu_length(1476).start().await.unwrap();
    assert!(node.server().is_none() && node.identity().is_none());
    assert_eq!(reserves(&node), (Some(128), None));
    assert!(
        node.broadcast_i_am().await.is_err(),
        "no Device to announce"
    );

    let peer = peer(&wire).await;
    peer.who_is(Broadcast::Global, None).await.unwrap();
    let name = PropertyIdentifier::OBJECT_NAME;
    let to = Wire::mac(NODE);
    let read = peer.read_property(&to, device_oid(), name, None);
    assert!(read.await.is_err(), "nothing answers the read");
    // The Who-Is and the read reached the node, which has no server.
    wait_until_for(WAIT, "the requests are counted", async || {
        node.counters().classifier.no_server_role == 2
    })
    .await;
    assert!(sent.frames().is_empty(), "a silent client sent something");
    assert_eq!(node.counters().server_seat, Default::default());

    // Its client asks a node that serves.
    let (other, _) = builder_at(&wire, 3);
    let other_identity = DeviceIdentity::new(1003, 42).unwrap();
    let mut other = other.device(other_identity).start().await.unwrap();
    let client = node.client().unwrap();
    assert_eq!(client.max_apdu_length(), 1476);
    let other_device = ObjectIdentifier::new(ObjectType::DEVICE, 1003).unwrap();
    let to = Wire::mac(3);
    let read = client.read_property(&to, other_device, name, None);
    read.await.expect("the silent client is answered");

    peer.stop().await.unwrap();
    other.stop().await.unwrap();
    node.stop().await.unwrap();
}

/// A builder told neither what the node is, or both, is refused before the
/// link is touched, and the refusal names both calls.
#[tokio::test(start_paused = true)]
async fn a_builder_given_neither_or_both_is_refused_before_any_io() {
    let wire = Wire::new();
    let (neither, handle) = builder_at(&wire, NODE);
    let (text, _) = refusal(neither).await;
    assert!(
        text.contains("device()") && text.contains("silent_client()"),
        "{text}"
    );
    assert_eq!(handle.starts(), 0);

    let (both, handle) = builder_at(&wire, 3);
    let both = both.device(identity()).silent_client().database(database());
    let (text, database) = refusal(both).await;
    assert!(
        text.contains("device()") && text.contains("silent_client()"),
        "{text}"
    );
    assert!(text.contains("both"), "{text}");
    assert!(database.is_some(), "the database comes back");
    assert_eq!(handle.starts(), 0);
}

/// What describes or serves a Device is refused on a silent client, each
/// refusal naming its setter and `device()`: taken, it would do nothing.
#[tokio::test(start_paused = true)]
async fn a_silent_client_refuses_what_only_a_device_has() {
    let wire = Wire::new();
    let silent = || builder_at(&wire, NODE).0.silent_client();
    let reporter = ObjectIdentifier::new(ObjectType::AUDIT_REPORTER, 1).unwrap();
    let port = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 1).unwrap();
    let refusals = [
        (silent().server(read_only_server()), "server()"),
        (silent().database(database()), "database()"),
        (
            silent().device_storage_path("device.json"),
            "device_storage_path()",
        ),
        (
            silent().registered_network_port(port),
            "registered_network_port()",
        ),
        (
            silent().source_audit_reporter(reporter),
            "source_audit_reporter()",
        ),
    ];
    for (builder, setter) in refusals {
        let (text, database) = refusal(builder).await;
        assert!(text.contains(&format!("{setter} needs device()")), "{text}");
        assert_eq!(database.is_some(), setter == "database()", "{setter}");
    }
}

/// The settings of a node with a Device that need no link are refused by
/// the build, each naming what to change, and the database comes back as
/// given.
#[tokio::test(start_paused = true)]
async fn a_build_refuses_bad_settings_and_hands_back_the_database() {
    use bacnet_server::mutation::MutationPolicy;
    use bacnet_server::server::BACnetServer;
    let wire = Wire::new();
    let node = || builder_at(&wire, NODE).0.device(identity());
    let server = BACnetServer::<TestTransport>::generic_builder;
    let reporter = ObjectIdentifier::new(ObjectType::AUDIT_REPORTER, 1).unwrap();
    let port = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 1).unwrap();
    let zero = RequestSettings::new().with_apdu_timeout(Duration::ZERO);
    let segment = RequestSettings::new().with_segment_timeout(Duration::from_secs(9));
    let deciding = || server().mutation_policy(MutationPolicy::DenyAll);
    let refusals = [
        (node().queue_capacity(0), "queue capacity"),
        (node().requests(zero), "timeout"),
        (node().requests(segment), "APDU_Segment_Timeout"),
        (
            node().device_storage_path("device.json"),
            "device storage path",
        ),
        (node().server(server().database(database())), "database()"),
        (
            node().server(server().registered_network_port(port)),
            "registered_network_port()",
        ),
        (
            node().server(server().device_storage_path("device.json")),
            "device_storage_path()",
        ),
        // The standalone default, and a builder that decides nothing, let
        // any peer rewrite the audited Device's recipient.
        (node().source_audit_reporter(reporter), "decides mutations"),
        (
            node().server(server()).source_audit_reporter(reporter),
            "decides mutations",
        ),
    ];
    let mut db = database();
    let expected = db.len();
    for (builder, says) in refusals {
        let (text, database) = refusal(builder.database(db)).await;
        assert!(text.contains(says), "{says}: {text}");
        db = database.expect("the database comes back");
        assert_eq!(db.len(), expected, "{says}");
        assert!(db.get(&av7()).is_some(), "{says}");
    }
    // A server builder is typed by the transport, so the mapping comes first.
    let late = node().server(server()).map_transport(|transport| transport);
    let (text, database) = refusal(late.database(db)).await;
    assert!(
        text.contains("map_transport() came after server()"),
        "{text}"
    );
    let db = database.expect("the database comes back");
    // A reporter's node needs the database that holds it.
    let unbacked = node().server(deciding()).source_audit_reporter(reporter);
    let (text, database) = refusal(unbacked).await;
    assert!(text.contains("database()"), "{text}");
    assert!(database.is_none());
    // The same builder with the transport in the server's builder.
    let transport = wire.port(4).build();
    let (text, _) = refusal(node().server(server().transport(transport))).await;
    assert!(text.contains("has a transport"), "{text}");
    // What passed every check builds, and the node holds the database.
    let built = node().database(db).server(deciding()).build().await;
    assert!(built.unwrap().can_start());
}

/// What only the opened link tells is the build's to check too, while the
/// database is still the caller's: a prebuilt transport gives no address
/// before it is opened, so a source Audit binding to the node's own
/// address is refused once it is, and the database comes back.
#[tokio::test(start_paused = true)]
async fn a_build_checks_the_bindings_against_the_opened_link() {
    let wire = Wire::new();
    let logger = ObjectIdentifier::new(ObjectType::DEVICE, 999).unwrap();
    // Bindings route a source Reporter's records, so they are given beside
    // one, and the server that decides mutations it needs.
    let reporter = ObjectIdentifier::new(ObjectType::AUDIT_REPORTER, 1).unwrap();
    let node = |n| {
        builder_at(&wire, n)
            .0
            .device(identity())
            .database(database())
            .server(read_only_server())
            .source_audit_reporter(reporter)
    };
    let own = node(NODE).source_audit_device_binding(logger, Wire::mac(NODE));
    let refused = own
        .build()
        .await
        .err()
        .expect("a binding to the node itself");
    let (error, database) = refused.into_parts();
    let denied = bacnet_types::error::RemoteError::Error {
        class: bacnet_types::enums::ErrorClass::SERVICES,
        code: bacnet_types::enums::ErrorCode::SERVICE_REQUEST_DENIED,
    };
    assert_eq!(error.remote(), Some(denied), "{error:?}");
    let database = database.expect("the database comes back");
    assert!(database.get(&av7()).is_some());
    let other = node(3).source_audit_device_binding(logger, Wire::mac(PEER));
    assert!(other.build().await.is_ok(), "a binding to a peer");
}

/// Two refusals a start made before #2617 PR 5b are the build's: source
/// Audit bindings without a source Reporter, which would route nothing,
/// and a registered Network Port on a link that registers none (MS/TP or
/// BACnet/SC), before the link is opened. Each hands the database back.
/// A silent client's bindings are refused too: it sends no records.
#[tokio::test(start_paused = true)]
async fn a_build_refuses_bindings_without_a_reporter_and_a_port_off_ip() {
    use bacnet_transport::link::{MstpLink, ScSocketLink};
    use bacnet_transport::mstp::LoopbackSerial;
    use bacnet_transport::sc::LoopbackWebSocket;
    let wire = Wire::new();
    let logger = ObjectIdentifier::new(ObjectType::DEVICE, 999).unwrap();
    let refused = builder(&wire)
        .device(identity())
        .database(database())
        .source_audit_device_binding(logger, Wire::mac(PEER))
        .build()
        .await
        .map(drop)
        .unwrap_err();
    assert!(refused.database().is_some());
    let refused = Error::from(refused).to_string();
    assert!(
        refused.contains("need source_audit_reporter()"),
        "{refused}"
    );
    let refused = builder(&wire)
        .silent_client()
        .source_audit_device_binding(logger, Wire::mac(PEER))
        .build()
        .await
        .map(drop)
        .unwrap_err();
    let refused = Error::from(refused).to_string();
    assert!(
        refused.contains("need device() and source_audit_reporter()"),
        "{refused}"
    );
    for routed in [false, true] {
        let builder = builder(&wire).device(identity());
        let builder = if routed {
            builder.source_audit_routed_one_station_binding(logger, 7, MacAddr::from_slice(&[5]))
        } else {
            builder.source_audit_routed_device_binding(logger, 7, MacAddr::from_slice(&[5]))
        };
        let refused = Error::from(builder.build().await.map(drop).unwrap_err()).to_string();
        assert!(
            refused.contains("need source_audit_reporter()"),
            "{refused}"
        );
    }
    let port = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 1).unwrap();
    let uuid = [0x11; 16];
    let sc = ScSocketLink::new(LoopbackWebSocket::pair().0, [0x02, 0, 0, 0, 0, 3], uuid);
    let built = [
        Node::builder(MstpLink::new(LoopbackSerial::pair().0, 3))
            .device(identity())
            .database(database())
            .registered_network_port(port)
            .build()
            .await
            .map(drop),
        Node::builder(sc)
            .device(identity().with_device_uuid(uuid))
            .database(database())
            .registered_network_port(port)
            .build()
            .await
            .map(drop),
    ];
    for refused in built {
        let refused = refused.unwrap_err();
        assert!(refused.database().is_some());
        let refused = Error::from(refused).to_string();
        assert!(
            refused.contains("registered_network_port() needs a B/IP or B/IPv6 link"),
            "{refused}"
        );
    }
}

/// `max_apdu_length()` is a silent client's: a node with a Device takes its
/// identity's, so the build refuses it there rather than ignore it (#2886),
/// and refuses a silent client's below 50, which no request can state.
#[tokio::test(start_paused = true)]
async fn a_build_refuses_a_max_apdu_it_would_not_use() {
    let wire = Wire::new();
    let refused = builder(&wire)
        .device(identity())
        .max_apdu_length(480)
        .build()
        .await
        .map(drop)
        .unwrap_err();
    let refused = Error::from(refused).to_string();
    assert!(refused.contains("is a silent client's"), "{refused}");
    let refused = builder(&wire)
        .silent_client()
        .max_apdu_length(49)
        .build()
        .await
        .map(drop)
        .unwrap_err();
    let refused = Error::from(refused).to_string();
    assert!(refused.contains("below 50"), "{refused}");
    let node = builder(&wire).silent_client().max_apdu_length(50).build();
    assert!(node.await.is_ok(), "50 is the least a silent client takes");
}

/// A start refused before the link starts leaves the node ready, with its
/// database: `can_start()` is true and nothing was started. The builder's
/// own `start()` hands the database back, as the node goes with the call.
#[tokio::test(start_paused = true)]
async fn a_start_refused_before_the_link_keeps_the_node_ready() {
    let wire = Wire::new();
    // The database's Device is not the identity's.
    let other = DeviceIdentity::new(1002, 42).unwrap();
    let (builder, handle) = builder_at(&wire, NODE);
    let node = builder.device(other.clone()).database(database());
    let mut node = node.build().await.unwrap();
    let refused = node.start().await.expect_err("the Device differs");
    assert!(refused.database().is_none(), "the node keeps the database");
    assert!(node.can_start() && !node.is_running());
    assert_eq!(handle.starts(), 0, "the link was not started");
    let db = node.into_database().await.ok().expect("the node lets go");
    assert!(db.get(&av7()).is_some());

    let (builder, handle) = builder_at(&wire, 3);
    let refused = builder.device(other).database(db).start().await;
    let (_, database) = refused.err().expect("the Device differs").into_parts();
    assert!(database.expect("handed back").get(&av7()).is_some());
    assert_eq!(handle.starts(), 0);
}

/// A node starts once: after its stop, `start()` is `AlreadyStarted`, and
/// `into_database` gives its objects, with what peers wrote, to the next
/// node, which serves them. A running node keeps its database.
#[tokio::test(start_paused = true)]
async fn a_stopped_node_gives_its_database_to_the_next_node() {
    let wire = Wire::new();
    let node = builder(&wire).device(identity()).database(database());
    let node = node.start().await.unwrap();
    let peer = peer(&wire).await;
    let pv = PropertyIdentifier::PRESENT_VALUE;
    let to = Wire::mac(NODE);
    let written = peer.write_property(&to, av7(), pv, None, real(5.0), Some(8));
    written.await.expect("the default server takes a write");

    let node = node.into_database().await.err().expect("a running node");
    let mut node = node;
    node.stop().await.unwrap();
    let again = node.start().await.expect_err("a node starts once");
    assert!(matches!(
        again.error(),
        Error::State(bacnet_types::error::Lifecycle::AlreadyStarted, _)
    ));
    let db = node
        .into_database()
        .await
        .ok()
        .expect("a stopped node lets go");

    // The next node, on another address of the link, serves the same value.
    let next = builder_at(&wire, 3).0.device(identity()).database(db);
    let mut next = next.start().await.unwrap();
    let to = Wire::mac(3);
    let ack = peer.read_property(&to, av7(), pv, None).await.unwrap();
    assert_eq!(ack.property_value, real(5.0));
    peer.stop().await.unwrap();
    next.stop().await.unwrap();
}

/// A node with no database to give, and one whose database another handle
/// still holds, come back from `into_database` as they were.
#[tokio::test(start_paused = true)]
async fn into_database_returns_the_node_when_it_cannot_let_go() {
    let wire = Wire::new();
    let silent = builder(&wire).silent_client().build().await.unwrap();
    let silent = silent.into_database().await.err().expect("no database");
    assert!(silent.can_start());

    let node = builder_at(&wire, 3)
        .0
        .device(identity())
        .database(database());
    let mut node = node.start().await.unwrap();
    let held = Arc::clone(node.server().unwrap().database());
    node.stop().await.unwrap();
    let node = node
        .into_database()
        .await
        .err()
        .expect("another handle holds it");
    drop(held);
    assert!(node.into_database().await.is_ok());
}

/// `map_transport` before `server` gives the node, its server and its
/// client the mapped type, with the link's handles kept.
#[tokio::test(start_paused = true)]
async fn a_mapped_transport_carries_the_server_and_the_handles() {
    use bacnet_server::server::BACnetServer;
    use bacnet_transport::link::LinkHandles;
    /// The application's own transport type around the link's.
    fn wrap(transport: TestTransport) -> TestTransport {
        transport
    }
    let wire = Wire::new();
    let tap = bacnet_transport::tap::FrameTap::new();
    let link =
        Prebuilt::new(wire.port(NODE).build()).handles(LinkHandles::default().with_frame_tap(tap));
    let mapped = Node::builder(link).device(identity()).map_transport(wrap);
    let server = BACnetServer::<TestTransport>::generic_builder();
    let mut node = mapped.server(server).start().await.unwrap();
    assert!(node.link().frame_tap.is_some() && node.link().bip.is_none());
    assert!(node.frames(4).is_some(), "the tap came through the wrap");
    assert!(node.server().is_some());
    node.stop().await.unwrap();
    assert!(node.frames(4).is_none(), "stopped");
}

/// A local proxy for the sizes the instruction count rows depend on
/// (`perf-counts.yml`, the node rows, counted on Linux arm64), so that a
/// change that grows them fails here before CI.
///
/// A future that holds a node, or builds one, pays for their size in its
/// own `poll`: #2617's step 5a first raised every node row by 16 to 17
/// instructions per request, all of it in the harness's outer future,
/// whose stack frame had grown from 13.7 kB to 21 kB with the builder's
/// settings moved through it by value (two more pages for the prologue to
/// probe on each poll). The builder now keeps its settings and the
/// server's builder boxed.
///
/// - `Node<BipTransport>`: 4288 bytes at most: its size on dev before
///   the step (1ec38e052), 4272, and the 16 of the server builder's
///   storage for BACnet/SC port activations (#2852,
///   `ServerConfig::sc_port_persistence`), which a node holds until
///   start.
/// - `NodeBuilder<BipLink>`: 304 bytes at most, the link spec and two
///   pointers (as the B/IP endpoint builder it replaced was).
///
/// Measured on aarch64 macOS, where the gates run; other targets lay the
/// runtime's types out differently.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn a_node_and_its_builder_stay_the_size_the_count_rows_were_measured_at() {
    use bacnet_transport::bip::BipTransport;
    use bacnet_transport::link::BipLink;
    let node = size_of::<Node<BipTransport>>();
    let builder = size_of::<NodeBuilder<BipLink>>();
    assert!(node <= 4288, "Node<BipTransport> is {node} bytes");
    assert!(builder <= 304, "NodeBuilder<BipLink> is {builder} bytes");
}
