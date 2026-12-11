//! The claimed Protocol_Revision against the session's data link (#2846,
//! #2852): a session on a BACnet/SC link, or on the application port of a
//! router with a BACnet/SC port, refuses a claim of revision 24. The build
//! refuses it, as it checks the claim against the opened link (before
//! #2617 PR 5b the start did).
use super::*;
use crate::Node;
use bacnet_network::router::{BACnetRouter, RouterApplicationPorts, RouterOptions, RouterPort};
use bacnet_server::server::BACnetServer;
use bacnet_transport::link::Prebuilt;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::data_link::DataLink;
use bacnet_types::protocol_revision::{ProtocolRevision, RevisionError};

fn link(mac: u8, link: DataLink) -> TestTransport {
    TestTransport::builder()
        .local_mac(&[mac])
        .data_link(link)
        .build()
}

/// Build and start a serving session claiming `claimed` on `transport`, and
/// stop it.
async fn start<T: TransportPort + 'static>(
    transport: T,
    claimed: ProtocolRevision,
) -> Result<(), Error> {
    let identity = crate::DeviceIdentity::new(2852, 0)
        .unwrap()
        .with_protocol_revision(claimed);
    let mut session = Node::builder(Prebuilt::new(transport))
        .device(identity)
        .server(BACnetServer::generic_builder())
        .build()
        .await
        .map_err(Error::from)?;
    session.start().await.map_err(Error::from)?;
    session.stop().await.map(|_| ())
}

fn stopped_at_23(result: Result<(), Error>) -> bool {
    matches!(
        result,
        Err(Error::Revision(RevisionError::SecureConnectPort { claimed, highest }))
            if claimed == ProtocolRevision::R24
                && highest == ProtocolRevision::HIGHEST_WITH_SECURE_CONNECT
    )
}

#[tokio::test]
async fn a_session_on_a_secure_connect_link_stops_at_23() {
    assert!(stopped_at_23(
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
async fn a_session_on_a_router_with_a_secure_connect_port_stops_at_23() {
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
            assert!(stopped_at_23(result), "{second:?} {claimed}");
        } else {
            result.unwrap();
        }
        let _ = router.stop().await;
    }
}
