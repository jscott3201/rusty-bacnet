//! The claimed Protocol_Revision against the node's data link (#2846,
//! #2852): from revision 24 a node on a BACnet/SC link, or on the
//! application port of a router with a BACnet/SC port, needs the link's
//! Network Port, through which its certificates are changed, so one that
//! declares none is refused before its link starts. What a declared port
//! needs is tested over a hub link (`tests/sc_port_store.rs`).
use super::*;
use crate::Node;
use bacnet_network::router::{BACnetRouter, RouterApplicationPorts, RouterOptions, RouterPort};
use bacnet_server::server::BACnetServer;
use bacnet_transport::link::Prebuilt;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::data_link::DataLink;
use bacnet_types::protocol_revision::ProtocolRevision;

fn link(mac: u8, link: DataLink) -> TestTransport {
    TestTransport::builder()
        .local_mac(&[mac])
        .data_link(link)
        .build()
}

/// Build and start a serving node claiming `claimed` on `transport`, and
/// stop it.
async fn start<T: TransportPort + 'static>(
    transport: T,
    claimed: ProtocolRevision,
) -> Result<(), Error> {
    let identity = crate::DeviceIdentity::new(2852, 0)
        .unwrap()
        .with_protocol_revision(claimed);
    let mut node = Node::builder(Prebuilt::new(transport))
        .device(identity)
        .server(BACnetServer::generic_builder())
        .build()
        .await
        .map_err(Error::from)?;
    node.start().await.map_err(Error::from)?;
    node.stop().await.map(|_| ())
}

fn needs_its_port(result: Result<(), Error>) -> bool {
    let said = result.unwrap_err().to_string();
    said.contains("needs the link's Network Port object")
}

#[tokio::test]
async fn a_node_on_a_secure_connect_link_needs_its_port_at_24() {
    assert!(needs_its_port(
        start(link(1, DataLink::Sc), ProtocolRevision::R24).await
    ));
    start(link(1, DataLink::Sc), ProtocolRevision::R23)
        .await
        .unwrap();
    start(link(1, DataLink::Bip), ProtocolRevision::R24)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_node_on_a_router_with_a_secure_connect_port_stops_at_23() {
    for (second, claimed, refused) in [
        (DataLink::Sc, ProtocolRevision::R24, true),
        (DataLink::Sc, ProtocolRevision::R23, false),
        (DataLink::Mstp, ProtocolRevision::R24, false),
    ] {
        let ports = vec![
            RouterPort::new(link(1, DataLink::Bip), 1),
            RouterPort::new(link(2, second), 2),
        ];
        let started = BACnetRouter::start(ports, RouterOptions::new())
            .await
            .unwrap();
        let (mut router, RouterApplicationPorts { server, .. }, _) =
            started.into_application_ports();
        let result = start(server, claimed).await;
        if refused {
            assert!(needs_its_port(result), "{second:?} {claimed}");
        } else {
            result.unwrap();
        }
        let _ = router.stop().await;
    }
}
