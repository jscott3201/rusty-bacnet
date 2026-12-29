//! The router's application port as the binding parks and lends it (#2071,
//! #3191), on loopback links.
use super::*;
use crate::app_transport::AppTransport;
use bacnet_network::router::{RouterOptions, RouterPort};
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::port::TransportPort;
use bacnet_types::error::Error;

/// A running router on networks 1 and 2, with the far end of each link.
async fn started() -> (StartedRouter, Vec<LoopbackTransport>) {
    let (one, far_one) = LoopbackTransport::pair(vec![0x11], vec![0x21]);
    let (two, far_two) = LoopbackTransport::pair(vec![0x12, 0x02], vec![0x22]);
    let started = BACnetRouter::start(
        vec![
            RouterPort::new(bacnet_transport::any::AnyTransport::Loopback(one), 1),
            RouterPort::new(bacnet_transport::any::AnyTransport::Loopback(two), 2),
        ],
        RouterOptions::new(),
    )
    .await
    .unwrap();
    (started, vec![far_one, far_two])
}

/// A router with an application parks one port at its start, which goes to
/// the first stack that takes it; one without parks none.
#[tokio::test]
async fn a_start_parks_one_port() {
    for application in [false, true] {
        let (started, _links) = started().await;
        let (mut router, slot) = Slot::park(application, started);
        assert_eq!(slot.take().is_some(), application);
        assert!(slot.take().is_none());
        router.stop().await.unwrap();
    }
}

#[tokio::test]
async fn the_wrapped_port_is_the_router_port_and_has_no_link() {
    let (started, _links) = started().await;
    let (mut router, slot) = Slot::park(true, started);
    let mut transport = AppTransport::from(slot.take().unwrap());
    assert!(transport.link().is_none());
    assert!(matches!(transport.as_bip(), Err(Error::Unsupported(_))));
    assert!(transport.bip_transport().is_none());
    assert!(transport.bip6_transport().is_none());
    // The longest of the router's MACs is the port's own.
    assert_eq!(transport.local_mac(), [0x12, 0x02]);
    assert!(transport.max_npdu_changes().is_some());
    let _receiver = transport.start().await.unwrap();
    // The entity is on both networks, so a local broadcast goes to each
    // (#2601), and a unicast with no DNET names no one station.
    assert_eq!(transport.attached_networks(), [1, 2]);
    let local = [0x01, 0x00, 0x10, 0x08];
    transport.send_broadcast(&local).await.unwrap();
    assert!(matches!(
        transport.send_unicast(&local, &[0x21]).await,
        Err(Error::InvalidArgument(message)) if message.to_string().contains("names no one station")
    ));
    router.stop().await.unwrap();
    // Every send after the router stops fails as this side's closed state
    // (#1833), not as a link's failure.
    let global_who_is = [0x01, 0x20, 0xFF, 0xFF, 0x00, 0xFF, 0x10, 0x08];
    match transport.send_broadcast(&global_who_is).await {
        Err(Error::State(bacnet_types::error::Lifecycle::Closed, _)) => {}
        other => panic!("expected the closed state, got {other:?}"),
    }
    transport.stop().await.unwrap();
}

#[tokio::test]
async fn a_link_passes_through() {
    let (link, _far) = LoopbackTransport::pair(vec![0x31], vec![0x32]);
    let mut transport = AppTransport::from(bacnet_transport::any::AnyTransport::Loopback(link));
    assert!(transport.link().is_some());
    assert_eq!(transport.local_mac(), [0x31]);
    assert!(matches!(
        transport.as_bip(),
        Err(Error::UnsupportedTransport { .. })
    ));
    let _receiver = transport.start().await.unwrap();
    transport.stop().await.unwrap();
}

/// A link's concrete B/IP and B/IPv6 transports are reachable through the
/// wrapper, and the kind with them (#2560).
#[test]
fn a_link_lends_its_concrete_transport() {
    use bacnet_transport::any::AnyTransport;
    use bacnet_transport::bip::BipTransport;
    use bacnet_transport::bip6::Bip6Transport;
    use bacnet_types::data_link::DataLink;

    let bip = AppTransport::from(AnyTransport::from(BipTransport::new(
        std::net::Ipv4Addr::LOCALHOST,
        0,
        std::net::Ipv4Addr::BROADCAST,
    )));
    assert_eq!(bip.data_link(), Some(DataLink::Bip));
    assert!(bip.bip_transport().is_some());
    assert!(bip.bip6_transport().is_none());

    let bip6 = AppTransport::from(AnyTransport::Bip6(Bip6Transport::new(
        std::net::Ipv6Addr::LOCALHOST,
        0,
        Some(1),
    )));
    assert_eq!(bip6.data_link(), Some(DataLink::Bip6));
    assert!(bip6.bip6_transport().is_some());
    assert!(bip6.bip_transport().is_none());
}
