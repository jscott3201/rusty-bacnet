//! A server on a BACnet/SC link holds its identity's BACnet/SC ports, and
//! those of a database the application supplies, to the link's VMAC at
//! start (#2852), and the SC server builder does so, with the identity's
//! UUID, before it dials.

use super::*;
use crate::server::test_transport::TestTransport;
use bacnet_endpoint_core::host::NodeIngress as _;
use bacnet_objects::DeviceIdentity;
use bacnet_objects::device_identity::{NetworkPortEntry, build_database_with_extra};
use bacnet_types::data_link::DataLink;
use bacnet_types::enums::NetworkType;

const VMAC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x01];
const UUID: [u8; 16] = [0x52; 16];

/// A device declaring `port`, with the Device_UUID a device with a
/// BACnet/SC port needs.
fn identity(port: NetworkPortEntry) -> DeviceIdentity {
    DeviceIdentity::new(2852, 0)
        .unwrap()
        .with_device_uuid(UUID)
        .with_network_port(port)
        .unwrap()
}

/// The SC port declared the old way: VIRTUAL with the VMAC.
fn virtual_port() -> NetworkPortEntry {
    NetworkPortEntry {
        network_type: NetworkType::VIRTUAL.to_raw(),
        sc: None,
        ..NetworkPortEntry::sc(2, 20, VMAC)
    }
}

/// Start a server with `identity` on a link of kind `link` whose MAC is
/// `VMAC`, and stop it again.
async fn start_on(link: DataLink, identity: DeviceIdentity) -> Result<(), Error> {
    let db = build_database_with_extra(&identity, Vec::new()).unwrap();
    start_with(link, identity, db).await
}

/// Start a server with `identity` and the database `db` on a link of kind
/// `link` whose MAC is `VMAC`, and stop it again.
async fn start_with(
    link: DataLink,
    identity: DeviceIdentity,
    db: ObjectDatabase,
) -> Result<(), Error> {
    // The link stays open while its sender is held.
    let (_inbound, rx) = tokio::sync::mpsc::channel(4);
    let transport = TestTransport::builder()
        .local_mac(&VMAC)
        .data_link(link)
        .inbound(rx)
        .build();
    let config = ServerConfig {
        device: identity,
        ..Default::default()
    };
    match BACnetServer::start(config, db, transport).await {
        Ok(mut server) => server.stop().await,
        Err(error) => Err(error.into()),
    }
}

#[tokio::test]
async fn a_start_on_an_sc_link_holds_the_identity_s_sc_ports_to_its_vmac() {
    let refused = start_on(DataLink::Sc, identity(NetworkPortEntry::sc(2, 20, [9; 6])))
        .await
        .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("Network Port 2 is a BACnet/SC port whose VMAC is not the link's"),
        "{refused}"
    );
    let refused = start_on(DataLink::Sc, identity(virtual_port()))
        .await
        .unwrap_err();
    assert!(
        refused.to_string().contains("Network Port 2 is VIRTUAL"),
        "{refused}"
    );
    start_on(DataLink::Sc, identity(NetworkPortEntry::sc(2, 20, VMAC)))
        .await
        .unwrap();
    // Another link has no VMAC to hold the port to, and no SC link beside
    // it to make a six-octet VIRTUAL port suspect.
    start_on(DataLink::Bip, identity(NetworkPortEntry::sc(2, 20, [9; 6])))
        .await
        .unwrap();
    start_on(DataLink::Bip, identity(virtual_port()))
        .await
        .unwrap();
}

/// The Network Port objects of a database the application supplies, which
/// the identity doesn't declare, are held to the rule its entries are: a
/// six-octet VIRTUAL port beside an SC link refused by name, an SC port
/// with another VMAC refused, and a Device_UUID needed once the database
/// holds an SC port, on any link.
#[tokio::test]
async fn a_supplied_database_s_ports_are_checked_at_start() {
    use bacnet_objects::network_port::NetworkPortObject;
    let plain = || DeviceIdentity::new(2852, 0).unwrap().with_device_uuid(UUID);
    let with_port = |identity: &DeviceIdentity, port: NetworkPortObject| {
        build_database_with_extra(identity, vec![Box::new(port)]).unwrap()
    };
    let old_style = || {
        NetworkPortObject::new_non_bip(
            9,
            "old",
            NetworkType::VIRTUAL,
            20,
            bacnet_types::MacAddr::from_slice(&VMAC),
            1476,
        )
        .unwrap()
    };
    let sc_port = |vmac| NetworkPortObject::new_sc(9, "sc", 20, vmac, 1476).unwrap();

    let refused = start_with(DataLink::Sc, plain(), with_port(&plain(), old_style()))
        .await
        .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("the database's Network Port 9 is VIRTUAL with a 6-octet MAC"),
        "{refused}"
    );
    let refused = start_with(DataLink::Sc, plain(), with_port(&plain(), sc_port([9; 6])))
        .await
        .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("the database's Network Port 9 is a BACnet/SC port whose VMAC"),
        "{refused}"
    );
    start_with(DataLink::Sc, plain(), with_port(&plain(), sc_port(VMAC)))
        .await
        .unwrap();
    // Off an SC link a VIRTUAL port is a virtual network's, and an SC port
    // has no VMAC to be held to.
    start_with(DataLink::Bip, plain(), with_port(&plain(), old_style()))
        .await
        .unwrap();
    start_with(DataLink::Bip, plain(), with_port(&plain(), sc_port([9; 6])))
        .await
        .unwrap();
    // No Device_UUID beside an SC port, on either link.
    let no_uuid = DeviceIdentity::new(2852, 0).unwrap();
    for link in [DataLink::Sc, DataLink::Bip] {
        let refused = start_with(link, no_uuid.clone(), with_port(&no_uuid, sc_port(VMAC)))
            .await
            .unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("so the device needs a Device_UUID"),
            "{link:?}: {refused}"
        );
    }
}

/// Start a server with `identity` on the application port of a router whose
/// ports are a B/IP link and a BACnet/SC link, and stop both.
async fn start_on_router(identity: DeviceIdentity) -> Result<(), Error> {
    use bacnet_network::router::{BACnetRouter, RouterApplicationPorts, RouterOptions, RouterPort};
    use bacnet_transport::port::TransportPort;
    // Each link stays open while its sender is held.
    let (links, _inbound): (Vec<TestTransport>, Vec<_>) = [(1, DataLink::Bip), (2, DataLink::Sc)]
        .into_iter()
        .map(|(mac, link)| {
            let (inbound, rx) = tokio::sync::mpsc::channel(4);
            let transport = TestTransport::builder()
                .local_mac(&[mac])
                .data_link(link)
                .inbound(rx)
                .build();
            (transport, inbound)
        })
        .unzip();
    let ports = links
        .into_iter()
        .zip([1, 2])
        .map(|(link, network)| RouterPort::new(link, network))
        .collect();
    let started = BACnetRouter::start(ports, RouterOptions::new())
        .await
        .unwrap();
    let (mut router, RouterApplicationPorts { server, .. }, _) = started.into_application_ports();
    assert_eq!(server.data_link(), None);
    let db = build_database_with_extra(&identity, Vec::new()).unwrap();
    let config = ServerConfig {
        device: identity,
        ..Default::default()
    };
    let result = match BACnetServer::start(config, db, server).await {
        Ok(mut server) => server.stop().await,
        Err(error) => Err(error.into()),
    };
    let _ = router.stop().await;
    result
}

/// Beside a router's BACnet/SC port the server does not know that port's
/// VMAC, so it compares none, but a six-octet VIRTUAL entry is still taken
/// for an SC port declared the old way.
#[tokio::test]
async fn beside_a_router_s_sc_port_only_the_virtual_entry_is_refused() {
    start_on_router(identity(NetworkPortEntry::sc(2, 20, [9; 6])))
        .await
        .unwrap();
    let refused = start_on_router(identity(virtual_port())).await.unwrap_err();
    assert!(
        refused.to_string().contains("Network Port 2 is VIRTUAL"),
        "{refused}"
    );
}

/// Start a server serving `identity` on a seat of a running BACnet/SC link
/// whose VMAC is `VMAC`, the seat built by hand (`ServerBuilder::seat`, no
/// node), and stop both.
async fn start_seated(identity: DeviceIdentity) -> Result<(), Error> {
    use bacnet_endpoint_core::coordinator::{
        NOTIFICATION_RESERVE, OutboundTransactionCoordinator, REQUESTER_RESERVE,
    };
    use bacnet_endpoint_core::endpoint_ingress::EndpointIngress;
    // The link stays open while its sender is held.
    let (_inbound, rx) = tokio::sync::mpsc::channel(4);
    let transport = TestTransport::builder()
        .local_mac(&VMAC)
        .data_link(DataLink::Sc)
        .inbound(rx)
        .build();
    let mut ingress = EndpointIngress::new(transport, 8);
    let _receivers = ingress.start().await.unwrap();
    let coordinator = Arc::new(OutboundTransactionCoordinator::with_reserves(
        REQUESTER_RESERVE,
        NOTIFICATION_RESERVE,
    ));
    let seat = ingress.server_seat(coordinator).unwrap();
    let db = build_database_with_extra(&identity, Vec::new()).unwrap();
    let built = BACnetServer::generic_builder()
        .device(identity)
        .database(db)
        .seat(seat)
        .build()
        .await;
    let result = match built {
        Ok(mut server) => server.stop().await,
        Err(error) => Err(error.into()),
    };
    ingress.stop().await.unwrap();
    result
}

/// A seated server serves its builder's own identity when no node's
/// session gave the seat one, so no one else checked it. Its link is
/// running, so it compares no VMAC, but it still refuses a six-octet
/// VIRTUAL entry, which needs none.
#[tokio::test]
async fn a_seated_server_refuses_a_virtual_entry_and_compares_no_vmac() {
    start_seated(identity(NetworkPortEntry::sc(2, 20, [9; 6])))
        .await
        .unwrap();
    let refused = start_seated(identity(virtual_port())).await.unwrap_err();
    assert!(
        refused.to_string().contains("Network Port 2 is VIRTUAL"),
        "{refused}"
    );
}

#[cfg(feature = "sc-tls")]
mod sc_builder {
    use super::*;
    use crate::server::sc_builder::{TEST_DEVICE_UUID, test_tls_config};

    /// The refusal `build` gives for `identity` on a hub URL no dial can
    /// use, so a refusal before the dial reads differently from the dial's.
    async fn build(identity: DeviceIdentity) -> String {
        BACnetServer::sc_builder()
            .hub_url("not-a-websocket-url")
            .tls_config(test_tls_config())
            .vmac(VMAC)
            .device_uuid(TEST_DEVICE_UUID)
            .device(identity)
            .build()
            .await
            .map_err(Error::from)
            .err()
            .expect("no hub to dial")
            .to_string()
    }

    #[tokio::test]
    async fn the_sc_server_builder_checks_the_identity_before_it_dials() {
        let matching = |port| identity(port).with_device_uuid(TEST_DEVICE_UUID);
        let refused = build(matching(NetworkPortEntry::sc(2, 20, [9; 6]))).await;
        assert!(
            refused.contains("Network Port 2 is a BACnet/SC port whose VMAC is not the link's"),
            "{refused}"
        );
        let refused = build(matching(virtual_port())).await;
        assert!(refused.contains("Network Port 2 is VIRTUAL"), "{refused}");
        let other_uuid = identity(NetworkPortEntry::sc(2, 20, VMAC)).with_device_uuid([0x42; 16]);
        let refused = build(other_uuid).await;
        assert!(
            refused.contains("identity device UUID must equal builder device_uuid"),
            "{refused}"
        );
        // An identity that agrees goes on to the dial, which fails; one
        // with no UUID takes the builder's.
        for agrees in [
            identity(NetworkPortEntry::sc(2, 20, VMAC)).with_device_uuid([0; 16]),
            identity(NetworkPortEntry::sc(2, 20, VMAC)).with_device_uuid(TEST_DEVICE_UUID),
        ] {
            let dial = build(agrees).await;
            assert!(
                !dial.contains("Network Port") && !dial.contains("identity device UUID"),
                "{dial}"
            );
        }
    }
}
