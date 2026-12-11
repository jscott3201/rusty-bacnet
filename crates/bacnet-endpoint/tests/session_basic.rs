//! RB-15 basic session tests (Loopback, deterministic, no sleeps).
//!
//! Covers: one start/one stop, client-only, server-only, both roles,
//! concurrent request/response with equal inbound/outbound IDs.

use bacnet_endpoint::NodeBuilder;
use bacnet_endpoint::link::LinkSpec;
use std::time::Duration;

use bacnet_endpoint::{Node, read_only_server};
use bacnet_objects::analog::AnalogInputObject;
use bacnet_objects::database::ObjectDatabase;
use bacnet_transport::link::Prebuilt;
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_types::enums::{EngineeringUnits, ObjectType, PropertyIdentifier};

const WAIT: Duration = Duration::from_secs(2);

/// The queue and request settings these tests' nodes run with.
fn tuned<L: LinkSpec>(builder: NodeBuilder<L>) -> NodeBuilder<L> {
    builder.queue_capacity(16).requests(
        bacnet_types::request_settings::RequestSettings::new()
            .with_apdu_timeout(Duration::from_secs(1))
            .with_apdu_retries(0),
    )
}

fn database_with_analog(instance: u32, value: f32) -> ObjectDatabase {
    let mut db = ObjectDatabase::new();
    let mut analog =
        AnalogInputObject::new(instance, "test-input", EngineeringUnits::SQUARE_METERS).unwrap();
    analog.set_present_value(value);
    db.add(Box::new(analog)).unwrap();
    db
}

fn object_id(instance: u32) -> bacnet_types::primitives::ObjectIdentifier {
    bacnet_types::primitives::ObjectIdentifier::new(ObjectType::ANALOG_INPUT, instance).unwrap()
}

#[tokio::test(start_paused = true)]
async fn start_once_stop_once() {
    let (transport, _peer) = LoopbackTransport::pair(vec![0x01], vec![0x02]);
    let mut session = tuned(Node::builder(Prebuilt::new(transport)))
        .device(bacnet_endpoint::DeviceIdentity::new(901, 42).unwrap())
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    session.start().await.unwrap();
    // Second start fails (start-once).
    assert!(session.start().await.is_err());
    session.stop().await.unwrap();
    // Second stop fails (stop-once).
    assert!(session.stop().await.is_err());
}

#[tokio::test(start_paused = true)]
async fn client_only_and_server_only_compose() {
    // A client-only session has no server; either gives a client.
    let (client_transport, server_transport) = LoopbackTransport::pair(vec![0x01], vec![0x02]);
    let mut client = tuned(Node::builder(Prebuilt::new(client_transport)))
        .silent_client()
        .build()
        .await
        .unwrap();
    let mut server = tuned(Node::builder(Prebuilt::new(server_transport)))
        .device(bacnet_endpoint::DeviceIdentity::new(902, 42).unwrap())
        .database(database_with_analog(7, 42.0))
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    client.start().await.unwrap();
    server.start().await.unwrap();
    assert!(client.server().is_none());
    assert!(server.server().is_some());

    let ack = tokio::time::timeout(
        WAIT,
        client.client().unwrap().read_property(
            &[0x02],
            object_id(7),
            PropertyIdentifier::PRESENT_VALUE,
            None,
        ),
    )
    .await
    .expect("client read timed out")
    .expect("client read failed");
    assert_eq!(ack.object_identifier, object_id(7));

    client.stop().await.unwrap();
    server.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn both_roles_round_trip() {
    let (transport_a, transport_b) = LoopbackTransport::pair(vec![0x01], vec![0x02]);
    let mut session_a = tuned(Node::builder(Prebuilt::new(transport_a)))
        .device(bacnet_endpoint::DeviceIdentity::new(903, 42).unwrap())
        .database(database_with_analog(1, 11.0))
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    let mut session_b = tuned(Node::builder(Prebuilt::new(transport_b)))
        .device(bacnet_endpoint::DeviceIdentity::new(904, 42).unwrap())
        .database(database_with_analog(2, 22.0))
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    session_a.start().await.unwrap();
    session_b.start().await.unwrap();

    let ack = tokio::time::timeout(
        WAIT,
        session_a.client().unwrap().read_property(
            &[0x02],
            object_id(2),
            PropertyIdentifier::PRESENT_VALUE,
            None,
        ),
    )
    .await
    .expect("A->B timed out")
    .expect("A->B failed");
    assert_eq!(ack.object_identifier, object_id(2));

    let ack = tokio::time::timeout(
        WAIT,
        session_b.client().unwrap().read_property(
            &[0x01],
            object_id(1),
            PropertyIdentifier::PRESENT_VALUE,
            None,
        ),
    )
    .await
    .expect("B->A timed out")
    .expect("B->A failed");
    assert_eq!(ack.object_identifier, object_id(1));

    session_a.stop().await.unwrap();
    session_b.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn concurrent_equal_inbound_outbound_ids_stay_unambiguous() {
    // Both sessions start with empty coordinators, so both outbound requests
    // use numeric invoke ID 0 while each also serves an inbound request with
    // wire ID 0. The classifier (request vs terminal by PDU type) + coordinator
    // owner (Requester vs Notification) keeps them unambiguous.
    let (transport_a, transport_b) = LoopbackTransport::pair(vec![0x01], vec![0x02]);
    let mut session_a = tuned(Node::builder(Prebuilt::new(transport_a)))
        .device(bacnet_endpoint::DeviceIdentity::new(905, 42).unwrap())
        .database(database_with_analog(1, 1.0))
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    let mut session_b = tuned(Node::builder(Prebuilt::new(transport_b)))
        .device(bacnet_endpoint::DeviceIdentity::new(906, 42).unwrap())
        .database(database_with_analog(1, 2.0))
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    session_a.start().await.unwrap();
    session_b.start().await.unwrap();
    assert_eq!(session_a.active_leases(), 0);
    assert_eq!(session_b.active_leases(), 0);

    let client_a = session_a.client().unwrap();
    let client_b = session_b.client().unwrap();
    let (result_a, result_b) = tokio::join!(
        client_a.read_property(
            &[0x02],
            object_id(1),
            PropertyIdentifier::PRESENT_VALUE,
            None
        ),
        client_b.read_property(
            &[0x01],
            object_id(1),
            PropertyIdentifier::PRESENT_VALUE,
            None
        ),
    );
    // Both use invoke ID 0 on the wire; both must deliver (no cross-talk).
    assert!(result_a.is_ok(), "A->B failed: {result_a:?}");
    assert!(result_b.is_ok(), "B->A failed: {result_b:?}");
    assert_eq!(session_a.active_leases(), 0);
    assert_eq!(session_b.active_leases(), 0);

    session_a.stop().await.unwrap();
    session_b.stop().await.unwrap();
}
