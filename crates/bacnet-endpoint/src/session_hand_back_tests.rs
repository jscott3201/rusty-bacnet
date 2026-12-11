//! A refused build or start hands the object database back (#2766): a
//! build's refusal on each kind of link gives back the database it was
//! given, as given,
//! and a start that ends its session gives back the one it took. Either
//! serves every object from the next start.
use super::*;
use crate::{Node, NodeBuilder, read_only_server};
use bacnet_transport::bip::{BipMulticast, BipTransport};
use bacnet_transport::link::{BipLink, LinkSpec, MstpLink, Prebuilt, ScSocketLink};
use bacnet_transport::mstp::LoopbackSerial;
use bacnet_transport::sc::LoopbackWebSocket;
use bacnet_types::constructed::{BACnetAddress, BACnetRecipient};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};

fn identity() -> crate::DeviceIdentity {
    crate::DeviceIdentity::new(NODE_DEVICE, 42).unwrap()
}

fn objects(db: &ObjectDatabase) -> Vec<ObjectIdentifier> {
    db.object_list().collect()
}

/// The error and the database `refused` must carry.
fn handed_back(refused: StartError) -> (Error, ObjectDatabase) {
    match refused.into_parts() {
        (error, Some(db)) => (error, db),
        (error, None) => panic!("no database came back with: {error}"),
    }
}

/// A peer on `wire` reads every one of `objects` from the node.
async fn reads_every_object(wire: &Wire, objects: &[ObjectIdentifier]) {
    let peer = peer(wire).await;
    for &oid in objects {
        let read = peer
            .read_property(&Wire::mac(NODE), oid, PropertyIdentifier::OBJECT_NAME, None)
            .await;
        assert!(
            read.as_ref().is_ok_and(|ack| ack.object_identifier == oid),
            "{oid}: {read:?}"
        );
    }
    peer.stop().await.unwrap();
}

/// `database` serves each of its objects from a session on a good link.
async fn serves_every_object(database: ObjectDatabase) {
    let expected = objects(&database);
    let wire = Wire::new();
    let mut session = Node::builder(Prebuilt::new(wire.port(NODE).build()))
        .device(identity())
        .database(database)
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    session.start().await.unwrap();
    reads_every_object(&wire, &expected).await;
    session.stop().await.unwrap();
}

/// A routed source Audit binding to network 0, which every build refuses.
fn network_zero() -> (ObjectIdentifier, u16, MacAddr) {
    let device = ObjectIdentifier::new(ObjectType::DEVICE, 999).unwrap();
    (device, 0, MacAddr::from_slice(&[5]))
}

/// `node` with a source Audit Reporter, as a routed binding needs; the
/// build refuses the binding before it looks for the Reporter.
fn reporting<L: LinkSpec>(node: NodeBuilder<L>) -> NodeBuilder<L> {
    let reporter = ObjectIdentifier::new(ObjectType::AUDIT_REPORTER, 1).unwrap();
    node.server(read_only_server())
        .source_audit_reporter(reporter)
}

/// The database a refused build of `node`, given `db` and the Device,
/// hands back, and its error.
async fn refused_build<L: LinkSpec>(
    node: NodeBuilder<L>,
    db: ObjectDatabase,
) -> (Error, ObjectDatabase) {
    let built = node.device(identity()).database(db).build().await;
    handed_back(built.map(drop).expect_err("refused"))
}

/// A B/IP node's build gives the database back from a refusal of the
/// node's own (a route, a node setting) and from one of the link's (the
/// multicast group); it is the database given each time.
#[tokio::test(start_paused = true)]
async fn a_refused_bip_build_hands_the_database_back_as_given() {
    let mut db = database();
    let expected = objects(&db);
    let (device, network, mac) = network_zero();
    let group = BipMulticast::new(Ipv4Addr::new(239, 255, 0, 1)).unwrap();
    let local = || Node::builder(BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST));
    let wildcard = || BipLink::new(Ipv4Addr::UNSPECIFIED, 0, Ipv4Addr::BROADCAST);
    let refusals = [
        reporting(local()).source_audit_routed_device_binding(device, network, mac),
        local().queue_capacity(0),
        Node::builder(wildcard().multicast(Some(group))),
    ];
    for (n, builder) in refusals.into_iter().enumerate() {
        let (error, back) = refused_build(builder, db).await;
        assert_eq!(objects(&back), expected, "refusal {n}: {error}");
        db = back;
    }
    // A node setting is checked before the link's multicast group.
    let both = Node::builder(wildcard().multicast(Some(group))).queue_capacity(0);
    let (error, db) = refused_build(both, db).await;
    assert!(error.to_string().contains("queue capacity"), "{error}");
    serves_every_object(db).await;
}

/// An MS/TP node's build refusals, its link settings', the node's and a
/// route's, give the database back as given.
#[tokio::test(start_paused = true)]
async fn a_refused_mstp_build_hands_the_database_back_as_given() {
    let mut db = database();
    let expected = objects(&db);
    let (device, network, mac) = network_zero();
    let station = || Node::builder(MstpLink::new(LoopbackSerial::pair().0, 3));
    let station_link = || MstpLink::new(LoopbackSerial::pair().0, 3);
    let refusals = [
        Node::builder(station_link().max_master(2)),
        station().queue_capacity(0),
        reporting(station()).source_audit_routed_device_binding(device, network, mac),
    ];
    for (n, builder) in refusals.into_iter().enumerate() {
        let (error, back) = refused_build(builder, db).await;
        assert_eq!(objects(&back), expected, "refusal {n}: {error}");
        db = back;
    }
    // A node setting is checked before the source Audit bindings.
    let both = reporting(station())
        .source_audit_routed_device_binding(device, network, MacAddr::from_slice(&[5]))
        .queue_capacity(0);
    let (error, db) = refused_build(both, db).await;
    assert!(error.to_string().contains("queue capacity"), "{error}");
    // Serving over MS/TP takes a token-passing peer: `rb17_mstp_proof`
    // serves a refused build's database from an MS/TP node.
    serves_every_object(db).await;
}

/// A BACnet/SC node's build refusals give the database back as given. A
/// loopback node serves only with a hub's side of the handshake driven by
/// hand: `sc_link` dials a real hub, after a failed dial, to serve the
/// database from a BACnet/SC node.
#[tokio::test(start_paused = true)]
async fn a_refused_sc_build_hands_the_database_back_as_given() {
    let mut db = database();
    let expected = objects(&db);
    let (device, network, mac) = network_zero();
    let link = |vmac| ScSocketLink::new(LoopbackWebSocket::pair().0, vmac, [0x11; 16]);
    let vmac = [0x02, 0, 0, 0, 0, 0x01];
    let refusals = [
        Node::builder(link([0; 6])),
        Node::builder(link(vmac).heartbeat(Duration::from_secs(1), Duration::from_secs(2))),
        Node::builder(link(vmac)).queue_capacity(0),
        reporting(Node::builder(link(vmac)))
            .source_audit_routed_device_binding(device, network, mac),
    ];
    for (n, builder) in refusals.into_iter().enumerate() {
        let (error, back) = refused_build(builder, db).await;
        assert_eq!(objects(&back), expected, "refusal {n}: {error}");
        db = back;
    }
    serves_every_object(db).await;
}

/// A link that won't start ends the session, whose start hands back the
/// database it was given, or the stock one it built from the identity. The
/// session keeps nothing for a second start.
#[tokio::test(start_paused = true)]
async fn a_link_that_wont_start_hands_the_database_back() {
    for given in [true, false] {
        let wire = Wire::new();
        let refusing = wire
            .port(NODE)
            .start_gate(|| async { Err(Error::Transport(std::io::ErrorKind::AddrInUse.into())) })
            .build();
        let mut node = Node::builder(Prebuilt::new(refusing))
            .device(identity())
            .server(read_only_server());
        let expected = if given {
            let db = database();
            let expected = objects(&db);
            node = node.database(db);
            expected
        } else {
            vec![identity().device_oid()]
        };
        let mut session = node.build().await.unwrap();
        let (error, mut db) = handed_back(session.start().await.unwrap_err());
        assert!(matches!(error, Error::Transport(_)), "{error}");
        assert_eq!(objects(&db), expected);
        // Nothing serves it, so its claim is its holder's to set (#2846).
        assert!(!db.is_served());
        db.set_protocol_revision(db.protocol_revision()).unwrap();
        assert!(!session.can_start(), "the session ended");
        let again = session.start().await.unwrap_err();
        assert!(again.database().is_none(), "{again}");
        assert!(session.stop().await.is_err());
        serves_every_object(db).await;
    }
}

/// A refusal before the link starts leaves the session ready, its database
/// with it: the error carries none, and the corrected session serves it.
/// (Before #2617 PR 5b the refusal here was a serving session given no
/// identity, which the build now refuses; a Device the database does not
/// hold is refused before the link.)
#[tokio::test(start_paused = true)]
async fn a_refusal_before_the_link_keeps_the_database_with_the_session() {
    let wire = Wire::new();
    let db = database();
    let expected = objects(&db);
    let other = crate::DeviceIdentity::new(NODE_DEVICE + 1, 42).unwrap();
    let mut session = Node::builder(Prebuilt::new(wire.port(NODE).build()))
        .device(other)
        .database(db)
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    let refused = session.start().await.unwrap_err();
    assert!(
        refused.to_string().contains("must match identity"),
        "{refused}"
    );
    assert!(refused.database().is_none());
    assert!(
        session.can_start(),
        "the session can be corrected and retried"
    );
    let db = session
        .into_database()
        .await
        .ok()
        .expect("the session lets go");
    assert_eq!(objects(&db), expected, "the database came back whole");
    serves_every_object(db).await;
}

/// The station target Audit's recipient names, which the started link
/// reports as its broadcast endpoint.
const STATION: std::net::SocketAddrV4 =
    std::net::SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, 2), 0xBAC0);

/// [`database`] with its Device's Audit recipient at [`STATION`] and an
/// Audit Reporter, and the server that selects that Reporter.
fn audited() -> (ObjectDatabase, ServerBuilder<TestTransport>) {
    audited_db(database(), identity().device_oid())
}

/// `db`, whose Device is `device`, as [`audited`] makes [`database`].
fn audited_db<T: TransportPort + 'static>(
    mut db: ObjectDatabase,
    device: ObjectIdentifier,
) -> (ObjectDatabase, ServerBuilder<T>) {
    let mut mac = STATION.ip().octets().to_vec();
    mac.extend_from_slice(&STATION.port().to_be_bytes());
    provision_device(&mut db, device, &mac);
    let reporter = bacnet_objects::audit::AuditReporterObject::new(1, "Reporter").unwrap();
    db.add(Box::new(reporter)).unwrap();
    let audited = read_only_server().audit_reporters(bacnet_server::server::AuditReportersConfig {
        reporters: vec![ObjectIdentifier::new(ObjectType::AUDIT_REPORTER, 1).unwrap()],
    });
    (db, audited)
}

/// Give the Device of `db` the Audit recipient at `mac` on this network.
fn provision(db: &mut ObjectDatabase, mac: &[u8]) {
    provision_device(db, identity().device_oid(), mac);
}

/// Give `device` of `db` the Audit recipient at `mac` on this network.
fn provision_device(db: &mut ObjectDatabase, device: ObjectIdentifier, mac: &[u8]) {
    db.get_mut(&device)
        .unwrap()
        .device_authority_internal()
        .unwrap()
        .provision_audit_recipient(BACnetRecipient::Address(BACnetAddress {
            network_number: 0,
            mac_address: MacAddr::from_slice(mac),
        }))
        .unwrap();
}

/// A link that reports `broadcast` as its broadcast endpoint once
/// started, 10.0.0.255 before.
fn reporting_link(wire: &Wire, broadcast: std::net::SocketAddrV4) -> TestTransport {
    broadcasting(wire.port(NODE), broadcast)
}

/// `link`, reporting `broadcast` as its broadcast endpoint once started,
/// 10.0.0.255 before.
fn broadcasting(
    link: bacnet_transport::test_transport::TestTransportBuilder,
    broadcast: std::net::SocketAddrV4,
) -> TestTransport {
    let started = Arc::new(AtomicBool::new(false));
    let (on_start, on_broadcast) = (Arc::clone(&started), started);
    link.on_start(move || on_start.store(true, Ordering::Release))
        .on_bip_broadcast_endpoint(move || {
            Some(if on_broadcast.load(Ordering::Acquire) {
                broadcast
            } else {
                std::net::SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, 255), 0xBAC0)
            })
        })
        .build()
}

/// A server build the started link refuses ends the session; the start
/// hands the database back, as the server's refusal gave it, and it serves
/// every object from the next start. Target Audit's checks of the started
/// link, which reports the Audit recipient's address as its broadcast once
/// started, refuse after the link is up (#2752).
#[tokio::test(start_paused = true)]
async fn a_server_build_the_started_link_refuses_hands_the_database_back() {
    let (db, server) = audited();
    let expected = objects(&db);
    let link = reporting_link(&Wire::new(), STATION);
    let mut session = Node::builder(Prebuilt::new(link))
        .device(identity())
        .database(db)
        .server(server)
        .build()
        .await
        .unwrap();
    let (error, db) = handed_back(session.start().await.unwrap_err());
    assert!(
        error.remote()
            == Some(RemoteError::Error {
                class: ErrorClass::SERVICES,
                code: ErrorCode::SERVICE_REQUEST_DENIED,
            }),
        "{error}"
    );
    assert!(session.server().is_none());
    assert_eq!(objects(&db), expected);
    let wire = Wire::new();
    let unicast = std::net::SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, 255), 0xBAC0);
    let mut session = Node::builder(Prebuilt::new(reporting_link(&wire, unicast)))
        .device(identity())
        .database(db)
        .server(audited().1)
        .build()
        .await
        .unwrap();
    session.start().await.unwrap();
    reads_every_object(&wire, &expected).await;
    session.stop().await.unwrap();
}

/// Refusals once the start has built its server.
#[path = "session_hand_back_built_tests.rs"]
mod built;

/// A start refused after it published its registered Network Port, bound
/// to an ephemeral UDP port, hands the port back as configured (UDP 0), so
/// the next start reserves it again on another ephemeral port.
#[tokio::test]
async fn a_published_port_comes_back_as_configured() {
    let port = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 1).unwrap();
    let identity = crate::DeviceIdentity::new(785, 555)
        .unwrap()
        .with_bip_port(1, 0, Ipv4Addr::LOCALHOST, 0)
        .unwrap();
    let link = || BipTransport::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST);
    // A server build the started link refuses, as above, comes after the
    // link started and the port was published. (Before #2617 PR 5b the
    // refusal here was a client-only session's APDU size, which no request
    // could state; a node with a database serves it, at its identity's
    // size.)
    let (db, server) = audited_db(identity.build_database().unwrap(), identity.device_oid());
    let refusing = TestTransport::builder()
        .inner(link())
        .unicast(bacnet_transport::test_transport::SendMode::Forward)
        .broadcast(bacnet_transport::test_transport::SendMode::Forward);
    let mut session = Node::builder(Prebuilt::new(broadcasting(refusing, STATION)))
        .device(identity.clone())
        .database(db)
        .registered_network_port(port)
        .server(server)
        .build()
        .await
        .unwrap();
    let (_, db) = handed_back(session.start().await.unwrap_err());
    let mut session = Node::builder(Prebuilt::new(link()))
        .device(identity)
        .database(db)
        .registered_network_port(port)
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    session.start().await.unwrap();
    assert!(
        session
            .bip_local_address()
            .is_some_and(|bound| bound.port() != 0)
    );
    session.stop().await.unwrap();
}

/// A session's database is frozen at its claim from the start to the stop
/// and no longer (#2846): while the session runs every change of the claim
/// is refused, the one to the claim it has included, and once it has
/// stopped the database takes one again.
#[tokio::test(start_paused = true)]
async fn the_claim_is_fixed_from_the_start_of_a_session_to_its_stop() {
    use bacnet_types::protocol_revision::RevisionError;
    let wire = Wire::new();
    let mut session = Node::builder(Prebuilt::new(wire.port(NODE).build()))
        .device(identity())
        .database(database())
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    session.start().await.unwrap();
    let db = Arc::clone(session.database.as_ref().expect("the session's database"));
    let claimed = db.read().await.protocol_revision();
    assert!(db.read().await.is_served());
    assert!(matches!(
        db.write().await.set_protocol_revision(claimed),
        Err(Error::Revision(RevisionError::Serving { claimed: kept })) if kept == claimed
    ));
    session.stop().await.unwrap();
    assert!(!db.read().await.is_served());
    db.write().await.set_protocol_revision(claimed).unwrap();
}

/// The session marks its database served before it starts its link, so a
/// start cancelled while the link comes up, which leaves the session
/// running, leaves the claim fixed too (#2846); the stop lets go of it.
#[tokio::test(start_paused = true)]
async fn a_start_cancelled_after_the_link_leaves_the_claim_fixed_until_the_stop() {
    use bacnet_types::protocol_revision::RevisionError;
    let wire = Wire::new();
    let mut session = Node::builder(Prebuilt::new(wire.port(NODE).build()))
        .device(identity())
        .database(database())
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    let pauses = super::super::StartPauses {
        after_link: Duration::from_secs(5),
        ..Default::default()
    };
    let start = Box::pin(super::super::START_PAUSES.scope(pauses, session.start()));
    assert!(
        tokio::time::timeout(Duration::from_millis(10), start)
            .await
            .is_err()
    );
    assert!(session.is_running(), "the cancelled start left it running");
    let db = Arc::clone(session.database.as_ref().expect("the session's database"));
    let claimed = db.read().await.protocol_revision();
    assert!(db.read().await.is_served());
    assert!(matches!(
        db.write().await.set_protocol_revision(claimed),
        Err(Error::Revision(RevisionError::Serving { .. }))
    ));
    session.stop().await.unwrap();
    assert!(!db.read().await.is_served());
    db.write().await.set_protocol_revision(claimed).unwrap();
}
