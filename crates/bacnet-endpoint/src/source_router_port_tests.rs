//! A source Audit Reporter on a node that runs on a router's application
//! port (#3191). The port has no link of its own, so a binding there names
//! its Device by network, the router's own networks included. The router's
//! table picks the way, and the node's router query, a network message the
//! port refuses, is not needed.
use super::*;
use crate::{Node, NodeBuilder};
use bacnet_network::router::{BACnetRouter, RouterApplicationPort, RouterOptions, RouterPort};
use bacnet_transport::link::Prebuilt;
use bacnet_transport::loopback::LoopbackTransport;

/// The router's MAC on network 2.
const ROUTER: [u8; 1] = [0xFD];
/// The recipient Device 999's MAC on network 2.
const STATION: [u8; 1] = [5];

/// A router between networks 1 and 2, its application port, and the station
/// end of each network.
async fn router() -> (BACnetRouter, RouterApplicationPort, [LoopbackTransport; 2]) {
    let (near, quiet) = LoopbackTransport::pair(vec![0xFE], vec![1]);
    let (far, station) = LoopbackTransport::pair(ROUTER.to_vec(), STATION.to_vec());
    let ports = vec![RouterPort::new(near, 1), RouterPort::new(far, 2)];
    let started = BACnetRouter::start(ports, RouterOptions::new())
        .await
        .unwrap();
    let (router, port, _) = started.into_application_port();
    (router, port, [quiet, station])
}

/// A node on `port` whose Reporter's Device recipient is Device 999, bound
/// on network 2 at [`STATION`].
fn reporting_on(port: RouterApplicationPort) -> NodeBuilder<Prebuilt<RouterApplicationPort>> {
    reporting(Prebuilt::new(port)).source_audit_routed_device_binding(
        oid(ObjectType::DEVICE, 999),
        2,
        MacAddr::from_slice(&STATION),
    )
}

fn address(network_number: u16, mac: &[u8]) -> BACnetRecipient {
    BACnetRecipient::Address(BACnetAddress {
        network_number,
        mac_address: MacAddr::from_slice(mac),
    })
}

/// Provision `recipient` on Device 123 of `db`.
fn provision(db: &mut ObjectDatabase, recipient: BACnetRecipient) {
    db.get_mut(&oid(ObjectType::DEVICE, 123))
        .unwrap()
        .device_authority()
        .unwrap()
        .provision_audit_recipient(recipient)
        .unwrap();
}

/// Whether `error` refuses an Audit recipient as naming no station here.
fn names_no_station(error: &Error) -> bool {
    matches!(error, Error::InvalidConfig(why)
        if why.to_string().contains("Audit recipient") && why.to_string().contains("by its network"))
}

/// Confirmed records reach Device 999, bound on one of the router's
/// networks.
#[tokio::test(start_paused = true)]
async fn a_routed_binding_delivers_from_a_routers_port() {
    confirmed_records_complete(None).await;
}

/// Confirmed records reach an Address on one of the router's networks, with
/// no Device bound at all (#3291).
#[tokio::test(start_paused = true)]
async fn an_address_recipient_takes_confirmed_records_on_a_routers_port() {
    confirmed_records_complete(Some(address(2, &STATION))).await;
}

/// Confirmed records reach [`STATION`] on network 2, and its answers
/// complete them: a record it leaves unanswered sets COMMUNICATION_FAILURE,
/// and the next, answered, clears it. The recipient is the `address` given,
/// or else Device 999, bound there.
async fn confirmed_records_complete(address: Option<BACnetRecipient>) {
    let (mut router, port, [_quiet, station]) = router().await;
    let mut db = provisioned();
    let binds_a_device = address.is_none();
    if let Some(address) = address {
        provision(&mut db, address);
    }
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
    let mut builder = Node::builder(Prebuilt::new(port))
        .device(crate::DeviceIdentity::new(123, 42).unwrap())
        .requests(
            RequestSettings::new()
                .with_apdu_timeout(Duration::from_secs(1))
                .with_apdu_retries(0),
        )
        .database(db)
        .server(allowing())
        .source_audit_reporter(selected());
    if binds_a_device {
        builder = builder.source_audit_routed_device_binding(
            oid(ObjectType::DEVICE, 999),
            2,
            MacAddr::from_slice(&STATION),
        );
    }
    let mut node = builder.start().await.unwrap();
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
    let (mut router, port, _links) = router().await;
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

/// Nor does an Address recipient with no network number: the port would
/// refuse each record to it, so the build refuses the recipient and hands
/// the database back, and the start does if it was provisioned since.
#[tokio::test]
async fn a_recipient_at_a_link_address_is_refused_on_a_routers_port() {
    for mac in [&STATION[..], &[]] {
        let (mut router, port, _links) = router().await;
        let mut db = provisioned();
        provision(&mut db, address(0, mac));
        let refused = reporting_on(port).database(db).build().await.err();
        let (error, database) = refused.expect("refused").into_parts();
        assert!(names_no_station(&error), "{mac:?}: {error}");
        assert!(database.is_some());
        router.stop().await.unwrap();
    }
    let (mut router, port, _links) = router().await;
    let mut node = reporting_on(port).build().await.unwrap();
    let database = Arc::clone(node.database.as_ref().unwrap());
    provision(&mut *database.write().await, address(0, &STATION));
    drop(database);
    let (error, _) = node.start().await.unwrap_err().into_parts();
    assert!(names_no_station(&error), "{error}");
    router.stop().await.unwrap();
}

/// Written while the node runs, a recipient with no route is refused and
/// the value stays: one with no network number, and one on a network the
/// router is not on. One naming a network the router is on is written: it
/// is a station on that network (#3291).
#[tokio::test(start_paused = true)]
async fn a_recipient_with_no_route_is_not_written_on_a_routers_port() {
    let (mut router, port, _links) = router().await;
    let mut node = reporting_on(port).start().await.unwrap();
    let recipient = async |node: &Node<RouterApplicationPort>| {
        let db = node.database.as_ref().unwrap().read().await;
        db.get(&oid(ObjectType::DEVICE, 123))
            .unwrap()
            .read_property(PropertyIdentifier::AUDIT_NOTIFICATION_RECIPIENT, None)
            .unwrap()
    };
    let before = recipient(&node).await;
    for refused in [address(0, &STATION), address(0, &[]), address(9, &STATION)] {
        let error = node.write_audit_recipient(Some(refused.clone())).await;
        assert!(
            matches!(&error, Err(Error::Remote(bacnet_types::error::RemoteError::Error { class, code }))
                if (*class, *code) == (ErrorClass::SERVICES, ErrorCode::SERVICE_REQUEST_DENIED)),
            "{refused:?}: {error:?}"
        );
        assert_eq!(recipient(&node).await, before, "{refused:?}");
    }
    for attached in [address(1, &[1]), address(2, &STATION)] {
        node.write_audit_recipient(Some(attached.clone()))
            .await
            .unwrap_or_else(|error| panic!("{attached:?}: {error}"));
        assert_ne!(recipient(&node).await, before, "{attached:?}");
        // Put the prior recipient back for the next check.
        node.write_audit_recipient(Some(address(2, &STATION)))
            .await
            .unwrap();
    }
    node.stop().await.unwrap();
    router.stop().await.unwrap();
}

/// Provisioned with the number of a network the router is on, an Address
/// recipient is delivered to that station on that network, whatever the
/// length of its MAC there (#3291). Here the router joins a B/IP-shaped
/// network 1, with six-octet MACs, and an MS/TP-shaped network 2, with
/// one-octet MACs: the application port's own MAC is the longer, six-octet
/// one, so the one-octet MAC is shorter than it.
#[tokio::test(start_paused = true)]
async fn an_address_recipient_on_each_attached_network_gets_records() {
    const BIP_ROUTER: [u8; 6] = [0x02, 0, 0, 0, 0, 1];
    const BIP_STATION: [u8; 6] = [0x02, 0, 0, 0, 0, 2];
    const MSTP_ROUTER: [u8; 1] = [0xFD];
    const MSTP_STATION: [u8; 1] = [5];
    for (network, mac) in [(1u16, &BIP_STATION[..]), (2u16, &MSTP_STATION[..])] {
        let (near, quiet) = LoopbackTransport::pair(BIP_ROUTER.to_vec(), BIP_STATION.to_vec());
        let (far, station) = LoopbackTransport::pair(MSTP_ROUTER.to_vec(), MSTP_STATION.to_vec());
        let started = BACnetRouter::start(
            vec![RouterPort::new(near, 1), RouterPort::new(far, 2)],
            RouterOptions::new(),
        )
        .await
        .unwrap();
        let (mut router, port, _) = started.into_application_port();
        let mut db = provisioned();
        provision(&mut db, address(network, mac));
        let mut resets = AuditOperationFlags::empty();
        resets.insert(AuditOperation::DEVICE_RESET);
        db.get_mut(&selected())
            .unwrap()
            .audit_reporter_mut()
            .unwrap()
            .configure(
                AuditLevel::AUDIT_ALL,
                resets,
                false,
                None,
                BACnetPriorityFilter::empty(),
                None,
            )
            .unwrap();
        let mut node = Node::builder(Prebuilt::new(port))
            .device(crate::DeviceIdentity::new(123, 42).unwrap())
            .database(db)
            .server(allowing())
            .source_audit_reporter(selected())
            .start()
            .await
            .unwrap();
        let (mut peer_quiet, mut peer_station) =
            (NetworkLayer::new(quiet), NetworkLayer::new(station));
        let mut rx1 = peer_quiet.start().await.unwrap();
        let mut rx2 = peer_station.start().await.unwrap();
        node.report_device_reset_local().await.unwrap();
        let rx = if network == 1 { &mut rx1 } else { &mut rx2 };
        let received = bounded_for(WAIT, rx.recv()).await.unwrap();
        let (record, _) = notification(&received, false);
        assert_eq!(record.operation, AuditOperation::DEVICE_RESET);
        let expected = if network == 1 {
            &BIP_ROUTER[..]
        } else {
            &MSTP_ROUTER[..]
        };
        assert_eq!(
            received.source_mac.as_slice(),
            expected,
            "network {network}"
        );
        node.stop().await.unwrap();
        peer_quiet.stop().await.unwrap();
        peer_station.stop().await.unwrap();
        router.stop().await.unwrap();
    }
}
