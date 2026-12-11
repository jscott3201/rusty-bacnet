//! RB-18 public API tests (Loopback + real B/IP loopback, deterministic).
//!
//! Covers the promotion contract: public paths resolve, the session's
//! client is `Send + Sync` (one kept past its session fails closed), owner
//! shutdown with a live client, use-after-stop, role teardown while others
//! remain, migration-adapter builds, and BBMD experimental ordering.
//! Wire proofs stay in `rb16_*` / `rb17_*`; this file asserts the API shape.

use bacnet_endpoint::NodeBuilder;
use bacnet_endpoint::link::LinkSpec;
use std::net::Ipv4Addr;
use std::time::Duration;

// Promotion list resolves at both module and top-level paths.
use bacnet_client::client::BACnetClient;
use bacnet_endpoint::DeviceIdentity as TopIdentity;
use bacnet_endpoint::identity::{DeviceIdentity, NetworkPortEntry, build_database_with_extra};
use bacnet_endpoint::{Node, PolicyCountersSnapshot, SessionExit, read_only_server};
use bacnet_objects::analog::AnalogInputObject;
use bacnet_transport::link::Prebuilt;
use bacnet_transport::link::{BipLink, MstpLink, ScSocketLink};
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::mstp::LoopbackSerial;
use bacnet_types::enums::{EngineeringUnits, ObjectType, PropertyIdentifier};

const WAIT: Duration = Duration::from_secs(5);

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn promoted_paths_and_thread_safety_resolve() {
    // Top-level re-exports name the same types (pass-by-value proves it).
    fn takes_top_identity(_: TopIdentity) {}
    fn takes_mod(identity: DeviceIdentity) {
        takes_top_identity(identity);
    }
    let _ = takes_mod;
    // The session's client is Send + Sync: it is shared behind an `Arc`.
    assert_send_sync::<BACnetClient<LoopbackTransport>>();
    // Node-level types resolve, and a node builds on each kind of link.
    let _ = PolicyCountersSnapshot::default();
    let _ = SessionExit::ReceiversClosed;
    let _ = NetworkPortEntry::bip(1, 0, Ipv4Addr::LOCALHOST, 47808);
    let (ws, _hub) = bacnet_transport::sc::LoopbackWebSocket::pair();
    let _ = Node::builder(ScSocketLink::new(ws, [0x02; 6], [0x11; 16]));
    let _ = Node::builder(BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST));
    let _ = Node::builder(MstpLink::new(LoopbackSerial::pair().0, 3));
}

/// The queue and request settings these tests' nodes run with.
fn tuned<L: LinkSpec>(builder: NodeBuilder<L>) -> NodeBuilder<L> {
    builder.queue_capacity(8).requests(
        bacnet_types::request_settings::RequestSettings::new()
            .with_apdu_timeout(Duration::from_millis(200))
            .with_apdu_retries(0),
    )
}

fn object_id(instance: u32) -> bacnet_types::primitives::ObjectIdentifier {
    bacnet_types::primitives::ObjectIdentifier::new(ObjectType::ANALOG_INPUT, instance).unwrap()
}

#[tokio::test(start_paused = true)]
async fn owner_shutdown_with_live_handles_fails_closed() {
    let (ta, tb) = LoopbackTransport::pair(vec![0x01], vec![0x02]);
    let mut db = bacnet_objects::database::ObjectDatabase::new();
    let mut ai = AnalogInputObject::new(1, "rb18", EngineeringUnits::SQUARE_METERS).unwrap();
    ai.set_present_value(1.0);
    db.add(Box::new(ai)).unwrap();
    let mut a = tuned(Node::builder(Prebuilt::new(ta)))
        .device(bacnet_endpoint::DeviceIdentity::new(901, 42).unwrap())
        .database(db)
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    let mut b = tuned(Node::builder(Prebuilt::new(tb)))
        .device(bacnet_endpoint::DeviceIdentity::new(902, 42).unwrap())
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    a.start().await.unwrap();
    b.start().await.unwrap();

    // The session's client, alive while it runs.
    let live_client = a.client().unwrap();

    // Owner shutdown with the client alive: stop joins, the client fails closed.
    a.stop().await.unwrap();
    assert!(
        live_client
            .read_property(
                &[0x02],
                object_id(1),
                PropertyIdentifier::PRESENT_VALUE,
                None
            )
            .await
            .is_err()
    );
    // A stopped session gives no client and has no server.
    drop(live_client);
    assert!(a.client().is_err());
    assert!(a.server().is_none());

    b.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn use_after_stop_fails_closed() {
    let (t, _p) = LoopbackTransport::pair(vec![0x01], vec![0x02]);
    let mut s = tuned(Node::builder(Prebuilt::new(t)))
        .device(bacnet_endpoint::DeviceIdentity::new(903, 42).unwrap())
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    s.start().await.unwrap();
    let client = s.client().unwrap();
    s.stop().await.unwrap();
    // Second stop is stop-once error, not a hang.
    assert!(s.stop().await.is_err());
    // Broadcast without running errors (no invented device, no send).
    assert!(s.broadcast_i_am().await.is_err());
    // The client fails closed after stop.
    assert!(
        tokio::time::timeout(
            WAIT,
            client.read_property(
                &[0x02],
                object_id(1),
                PropertyIdentifier::PRESENT_VALUE,
                None
            )
        )
        .await
        .expect("post-stop call hung")
        .is_err()
    );
}

#[tokio::test(start_paused = true)]
async fn role_teardown_while_other_session_remains() {
    // A silent client and a Device node (before #2617 PR 5b a client-only
    // and a server-only session): stopping the Device leaves the client
    // node running (is_running) while its reads fail; the client owner
    // still drives its own stop.
    let (tc, ts) = LoopbackTransport::pair(vec![0x01], vec![0x02]);
    let mut db = bacnet_objects::database::ObjectDatabase::new();
    let mut ai =
        AnalogInputObject::new(9, "rb18-teardown", EngineeringUnits::SQUARE_METERS).unwrap();
    ai.set_present_value(9.0);
    db.add(Box::new(ai)).unwrap();
    let mut client = tuned(Node::builder(Prebuilt::new(tc)))
        .silent_client()
        .build()
        .await
        .unwrap();
    let mut server = tuned(Node::builder(Prebuilt::new(ts)))
        .device(bacnet_endpoint::DeviceIdentity::new(904, 42).unwrap())
        .database(db)
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    client.start().await.unwrap();
    server.start().await.unwrap();

    let reader = client.client().unwrap();
    let ack = tokio::time::timeout(
        WAIT,
        reader.read_property(
            &[0x02],
            object_id(9),
            PropertyIdentifier::PRESENT_VALUE,
            None,
        ),
    )
    .await
    .expect("pre-teardown read hung")
    .expect("pre-teardown read failed");
    assert_eq!(ack.object_identifier, object_id(9));

    // Tear down the server role owner; the client session remains running.
    server.stop().await.unwrap();
    assert!(client.is_running());
    assert!(
        tokio::time::timeout(
            WAIT,
            reader.read_property(
                &[0x02],
                object_id(9),
                PropertyIdentifier::PRESENT_VALUE,
                None,
            )
        )
        .await
        .expect("post-teardown read hung")
        .is_err()
    );
    client.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn detached_handles_survive_drop_as_fail_closed_values() {
    let (ta, tb) = LoopbackTransport::pair(vec![0x01], vec![0x02]);
    let mut a = tuned(Node::builder(Prebuilt::new(ta)))
        .device(bacnet_endpoint::DeviceIdentity::new(905, 42).unwrap())
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    let mut b = tuned(Node::builder(Prebuilt::new(tb)))
        .device(bacnet_endpoint::DeviceIdentity::new(906, 42).unwrap())
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    a.start().await.unwrap();
    b.start().await.unwrap();
    let detached_client = std::sync::Arc::new(a.client().unwrap());
    // Shared behind an `Arc`, it moves across tasks while bound.
    let moved = std::sync::Arc::clone(&detached_client);
    tokio::spawn(async move { drop(moved) }).await.unwrap();
    drop(a);
    assert!(
        !detached_client
            .read_property(
                &[0x02],
                object_id(1),
                PropertyIdentifier::PRESENT_VALUE,
                None
            )
            .await
            .is_ok()
    );
    b.stop().await.unwrap();
}

#[tokio::test]
async fn migration_adapters_build_unstarted() {
    // Doc-level adapters (no facade code): each old standalone shape maps to
    // an unstarted endpoint build with zero leases.
    let bip = Node::builder(BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST))
        .silent_client()
        .build()
        .await
        .unwrap();
    assert_eq!(bip.active_leases(), 0);

    let id = DeviceIdentity::new(1001, 42).unwrap();
    let db = build_database_with_extra(&id, Vec::new()).unwrap();
    let server = Node::builder(BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST))
        .device(id)
        .database(db)
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    assert_eq!(server.active_leases(), 0);

    let (ws, _hub) = bacnet_transport::sc::LoopbackWebSocket::pair();
    let sc = Node::builder(ScSocketLink::new(ws, [0x02; 6], [0x44; 16]))
        .silent_client()
        .build()
        .await
        .unwrap();
    assert_eq!(sc.active_leases(), 0);

    let (serial, _peer) = LoopbackSerial::pair();
    let mstp = Node::builder(MstpLink::new(serial, 5))
        .silent_client()
        .build()
        .await
        .unwrap();
    assert_eq!(mstp.active_leases(), 0);
}

/// #958: a node on an MS/TP link hands out its transport's
/// counters, which keep counting while it runs and stay readable after
/// stop; a session on another link has none.
#[tokio::test(start_paused = true)]
async fn mstp_session_exposes_its_transport_counters() {
    use bacnet_transport::mstp::SerialPort;
    use bacnet_transport::mstp::codec::{Frame, FrameType};

    let (serial, peer) = LoopbackSerial::pair();
    let mut session = Node::builder(MstpLink::new(serial, 5))
        .device(DeviceIdentity::new(1005, 42).unwrap())
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    let diagnostics = session
        .link()
        .mstp
        .clone()
        .expect("the MS/TP link keeps the counters");
    assert_eq!(diagnostics.snapshot().mac.frames_received, 0);
    session.start().await.unwrap();

    // A token passed between two other stations.
    let mut wire = [0u8; 8];
    Frame::new(FrameType::TOKEN, 2, 1, &[])
        .encode_into(&mut wire)
        .unwrap();
    peer.write(&wire).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while diagnostics.snapshot().mac.frames_received == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the session's transport counted the frame");
    session.stop().await.unwrap();
    let after = session.link().mstp.as_ref().unwrap().snapshot();
    assert!(after.mac.frames_received >= 1);

    let bip = Node::builder(BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST))
        .silent_client()
        .build()
        .await
        .unwrap();
    assert!(bip.link().mstp.is_none());
}
