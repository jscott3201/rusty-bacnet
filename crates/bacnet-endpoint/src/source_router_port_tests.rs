//! A source Audit Reporter on a node that runs on a router's application
//! port (#3191). The port has no link of its own, so a binding there names
//! its Device by network, the router's own networks included. The router's
//! table picks the way, and the node's router query, a network message the
//! port refuses, is not needed.
use super::*;
use crate::Node;
use bacnet_network::router::{BACnetRouter, RouterOptions, RouterPort};
use bacnet_transport::link::Prebuilt;
use bacnet_transport::loopback::LoopbackTransport;

/// The router's MAC on network 2.
const ROUTER: [u8; 1] = [0xFD];
/// The recipient Device 999's MAC on network 2.
const STATION: [u8; 1] = [5];

/// Confirmed records reach Device 999 on one of the router's networks, and
/// its answers complete them: a record it leaves unanswered sets
/// COMMUNICATION_FAILURE, and the next, answered, clears it.
#[tokio::test(start_paused = true)]
async fn a_routed_binding_delivers_from_a_routers_port() {
    let (near, _quiet) = LoopbackTransport::pair(vec![0xFE], vec![1]);
    let (far, station) = LoopbackTransport::pair(ROUTER.to_vec(), STATION.to_vec());
    let ports = vec![RouterPort::new(near, 1), RouterPort::new(far, 2)];
    let started = BACnetRouter::start(ports, RouterOptions::new())
        .await
        .unwrap();
    let (mut router, port, _) = started.into_application_port();
    let mut db = provisioned();
    let mut resets = AuditOperationFlags::empty();
    resets.insert(AuditOperation::DEVICE_RESET);
    db.get_mut(&selected())
        .unwrap()
        .audit_reporter_mut()
        .unwrap()
        .configure(
            AuditLevel::AUDIT_ALL,
            resets,
            true,
            None,
            BACnetPriorityFilter::empty(),
            None,
        )
        .unwrap();
    let mut node = Node::builder(Prebuilt::new(port))
        .device(crate::DeviceIdentity::new(123, 42).unwrap())
        .requests(
            RequestSettings::new()
                .with_apdu_timeout(Duration::from_secs(1))
                .with_apdu_retries(0),
        )
        .database(db)
        .server(allowing())
        .source_audit_reporter(selected())
        .source_audit_routed_device_binding(
            oid(ObjectType::DEVICE, 999),
            2,
            MacAddr::from_slice(&STATION),
        )
        .start()
        .await
        .unwrap();
    let mut peer = NetworkLayer::new(station);
    let mut rx = peer.start().await.unwrap();

    for (answered, expected) in [
        (false, Reliability::COMMUNICATION_FAILURE),
        (true, Reliability::NO_FAULT_DETECTED),
    ] {
        node.report_device_reset_local().await.unwrap();
        let received = bounded_for(WAIT, rx.recv()).await.unwrap();
        // From the router itself, on the network it is asked on.
        assert_eq!(received.source_mac.as_slice(), ROUTER);
        let (record, invoke_id) = notification(&received, true);
        assert_eq!(record.operation, AuditOperation::DEVICE_RESET);
        if answered {
            let mut ack = BytesMut::new();
            let simple = SimpleAck {
                invoke_id: invoke_id.unwrap(),
                service_choice: ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION,
            };
            encode_apdu(&mut ack, &Apdu::SimpleAck(simple)).unwrap();
            peer.send_apdu(&ack, &ROUTER, false, NetworkPriority::Normal)
                .await
                .unwrap();
        }
        wait_until_for(Duration::from_secs(10), "the record ends", async || {
            reliability(&node).await == expected.to_raw()
        })
        .await;
    }
    node.stop().await.unwrap();
    peer.stop().await.unwrap();
    router.stop().await.unwrap();
}

/// A link address names no station on the port, so a binding to one is
/// refused by the build, which hands the database back.
#[tokio::test]
async fn a_binding_to_a_link_address_is_refused_on_a_routers_port() {
    let (near, _quiet) = LoopbackTransport::pair(vec![0xFE], vec![1]);
    let (far, _station) = LoopbackTransport::pair(ROUTER.to_vec(), STATION.to_vec());
    let ports = vec![RouterPort::new(near, 1), RouterPort::new(far, 2)];
    let started = BACnetRouter::start(ports, RouterOptions::new())
        .await
        .unwrap();
    let (mut router, port, _) = started.into_application_port();
    let refused = Node::builder(Prebuilt::new(port))
        .device(crate::DeviceIdentity::new(123, 42).unwrap())
        .database(provisioned())
        .server(allowing())
        .source_audit_reporter(selected())
        .source_audit_device_binding(oid(ObjectType::DEVICE, 999), MacAddr::from_slice(&STATION))
        .build()
        .await
        .err()
        .expect("refused");
    let (error, database) = refused.into_parts();
    assert!(
        matches!(&error, Error::InvalidConfig(why) if why.to_string().contains("by its network")),
        "{error}"
    );
    assert!(database.is_some());
    router.stop().await.unwrap();
}
