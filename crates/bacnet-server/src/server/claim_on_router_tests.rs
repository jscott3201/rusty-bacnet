//! A server on a router's application port is held to every router port's
//! data link (#2846, #2852): with a BACnet/SC port among them a claim of
//! revision 24 is refused at start, as it is on a BACnet/SC link of the
//! server's own.

use super::*;
use crate::server::test_transport::TestTransport;
use bacnet_network::router::{BACnetRouter, RouterApplicationPorts, RouterOptions, RouterPort};
use bacnet_objects::DeviceIdentity;
use bacnet_objects::device_identity::build_database_with_extra;
use bacnet_transport::port::TransportPort;
use bacnet_types::data_link::DataLink;
use bacnet_types::protocol_revision::{ProtocolRevision, RevisionError};

/// Start a server claiming `claimed` on the application port of a router
/// whose two ports are a B/IP link and one of `second`.
async fn start_on_router(claimed: ProtocolRevision, second: DataLink) -> Result<(), Error> {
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

    let identity = DeviceIdentity::new(2852, 0)
        .unwrap()
        .with_protocol_revision(claimed);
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
    assert!(matches!(
        start_on_router(ProtocolRevision::R24, DataLink::Sc).await,
        Err(Error::Revision(RevisionError::SecureConnectPort { claimed, highest }))
            if claimed == ProtocolRevision::R24
                && highest == ProtocolRevision::HIGHEST_WITH_SECURE_CONNECT
    ));
    start_on_router(ProtocolRevision::R23, DataLink::Sc)
        .await
        .unwrap();
    // No BACnet/SC port: the top of the ladder is open.
    start_on_router(ProtocolRevision::HIGHEST, DataLink::Mstp)
        .await
        .unwrap();
}
