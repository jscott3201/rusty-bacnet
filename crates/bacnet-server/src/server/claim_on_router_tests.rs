//! A server on a router's application port is held to every router port's
//! data link (#2846, #2852): with a BACnet/SC port among them a claim of
//! revision 24 is refused at start. That port's certificates are the
//! router's, so no server behind it could put a peer's changes into effect,
//! and its database holds no port that says otherwise.

use super::*;
use crate::server::test_transport::TestTransport;
use bacnet_network::router::{BACnetRouter, RouterApplicationPorts, RouterOptions, RouterPort};
use bacnet_objects::DeviceIdentity;
use bacnet_objects::device_identity::{NetworkPortEntry, build_database_with_extra};
use bacnet_transport::port::TransportPort;
use bacnet_types::data_link::DataLink;
use bacnet_types::protocol_revision::ProtocolRevision;

/// Start a server claiming `claimed` on the application port of a router
/// whose two ports are a B/IP link and one of `second`; its identity
/// declares a BACnet/SC port with `declared`.
async fn start_on_router(
    claimed: ProtocolRevision,
    second: DataLink,
    declared: bool,
) -> Result<(), Error> {
    // Each link stays open while its sender is held.
    let (links, _inbound): (Vec<TestTransport>, Vec<_>) = [(1, DataLink::Bip), (2, second)]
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
    // The port has no link of its own, and names each of the router's.
    assert_eq!(server.data_link(), None);
    assert_eq!(server.attached_data_links(), [DataLink::Bip, second]);

    let mut identity = DeviceIdentity::new(2852, 0)
        .unwrap()
        .with_protocol_revision(claimed);
    if declared {
        let port = NetworkPortEntry::sc(2, 2, [0x02, 0, 0, 0, 0, 0x01]);
        identity = identity
            .with_device_uuid([0x52; 16])
            .with_network_port(port)
            .unwrap();
    }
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

#[tokio::test]
async fn a_router_with_a_secure_connect_port_stops_its_device_at_23() {
    let claimed = ProtocolRevision::R24;
    let said = start_on_router(claimed, DataLink::Sc, false).await;
    let said = said.unwrap_err().to_string();
    assert!(
        said.contains("needs the link's Network Port object"),
        "{said}"
    );
    // Declared, the port is not the server's own link's: it was lent none.
    let said = start_on_router(claimed, DataLink::Sc, true).await;
    let said = said.unwrap_err().to_string();
    assert!(
        said.contains("not the port of the server's own BACnet/SC link"),
        "{said}"
    );
    for declared in [false, true] {
        start_on_router(ProtocolRevision::R23, DataLink::Sc, declared)
            .await
            .unwrap();
    }
    // No BACnet/SC port: the top of the ladder is open.
    start_on_router(ProtocolRevision::HIGHEST, DataLink::Mstp, false)
        .await
        .unwrap();
}
