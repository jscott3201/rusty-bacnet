//! A node's identity check against a BACnet/SC link (#2852): one rule for
//! which declared ports are the link's
//! (`bacnet_objects::device_identity::sc_link_ports`), every one of them
//! must carry the link's VMAC, and a port declared VIRTUAL with a
//! VMAC-sized MAC is refused by name. A start holds an identity given on
//! any path to the same rule.
use crate::identity::{DeviceIdentity, NetworkPortEntry};
use crate::session::Node;
use bacnet_transport::link::{LinkSpec, Prebuilt, ScSocketLink};
use bacnet_transport::sc::{LoopbackWebSocket, ScTransport};
use bacnet_types::MacAddr;
use bacnet_types::enums::NetworkType;

const VMAC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x01];
const UUID: [u8; 16] = [0x42; 16];
const OTHER: &str = "is a BACnet/SC port whose VMAC is not the link's";

/// A port declared by hand: `instance`, `network_type`, `mac`.
fn port(instance: u32, network_type: NetworkType, mac: &[u8]) -> NetworkPortEntry {
    NetworkPortEntry {
        instance,
        network_type: network_type.to_raw(),
        mac: MacAddr::from_slice(mac),
        sc: None,
        ..NetworkPortEntry::sc(instance, 20, VMAC)
    }
}

fn identity(ports: &[NetworkPortEntry]) -> DeviceIdentity {
    let mut identity = DeviceIdentity::new(2852, 42)
        .unwrap()
        .with_device_uuid(UUID);
    for port in ports {
        identity = identity.with_network_port(port.clone()).unwrap();
    }
    identity
}

/// A BACnet/SC link over a loopback socket, with this node's VMAC and UUID.
fn link() -> ScSocketLink<LoopbackWebSocket> {
    ScSocketLink::new(LoopbackWebSocket::pair().0, VMAC, UUID)
}

/// The build's verdict on `ports` and, when it takes them, the MACs it
/// tells the link, which the link takes too.
fn check(ports: &[NetworkPortEntry]) -> Result<Vec<MacAddr>, String> {
    let (link, _server, prepared) = Node::builder(link())
        .device(identity(ports))
        .prepare()
        .map_err(|error| error.to_string())?;
    link.validate(prepared.link_node())
        .map_err(|error| format!("the link refused what the build took: {error}"))?;
    Ok(prepared.link_node().sc_port_macs().to_vec())
}

/// The three cases of the #2852 comment: a SECURE_CONNECT port with
/// another VMAC is refused, one with the link's is taken, and a VIRTUAL
/// loopback is not compared.
#[test]
fn a_secure_connect_port_is_compared_and_a_loopback_is_not() {
    let other = port(2, NetworkType::SECURE_CONNECT, &[9; 6]);
    let refused = check(std::slice::from_ref(&other)).unwrap_err();
    assert!(
        refused.contains(&format!("Network Port 2 {OTHER}")),
        "{refused}"
    );

    let ours = port(2, NetworkType::SECURE_CONNECT, &VMAC);
    assert_eq!(
        check(std::slice::from_ref(&ours)).unwrap(),
        [MacAddr::from_slice(&VMAC)]
    );

    let loopback = port(3, NetworkType::VIRTUAL, &[1]);
    assert!(check(std::slice::from_ref(&loopback)).unwrap().is_empty());
    assert_eq!(check(&[loopback, ours]).unwrap().len(), 1);
}

/// An SC port of our proprietary type, as `with_sc_port` declares one, is
/// compared the same way.
#[test]
fn a_port_from_with_sc_port_is_compared() {
    let ours = NetworkPortEntry::sc(2, 20, VMAC);
    assert_eq!(check(&[ours]).unwrap().len(), 1);
    let refused = check(&[NetworkPortEntry::sc(2, 20, [9; 6])]).unwrap_err();
    assert!(
        refused.contains(&format!("Network Port 2 {OTHER}")),
        "{refused}"
    );
}

/// Every declared candidate must agree with the link (#2852, decision 9):
/// two that disagree are refused, whichever comes first, and the refusal
/// names the one that differs.
#[test]
fn two_candidates_that_disagree_are_refused() {
    let ours = NetworkPortEntry::sc(2, 20, VMAC);
    let other = port(3, NetworkType::SECURE_CONNECT, &[9; 6]);
    for ports in [[ours.clone(), other.clone()], [other.clone(), ours.clone()]] {
        let refused = check(&ports).unwrap_err();
        assert!(
            refused.contains(&format!("Network Port 3 {OTHER}")),
            "{refused}"
        );
    }
    let both = [ours, port(3, NetworkType::SECURE_CONNECT, &VMAC)];
    assert_eq!(check(&both).unwrap().len(), 2);
}

/// A VIRTUAL entry with a six-octet MAC on a device with an SC link is
/// refused, naming it: almost certainly the SC port declared the old way.
#[test]
fn a_six_octet_virtual_entry_is_refused_by_name() {
    let old = port(2, NetworkType::VIRTUAL, &VMAC);
    let refused = check(std::slice::from_ref(&old)).unwrap_err();
    assert!(
        refused.contains("Network Port 2 is VIRTUAL with a 6-octet MAC"),
        "{refused}"
    );
    // Beside a port that agrees, too.
    let refused = check(&[NetworkPortEntry::sc(3, 20, VMAC), old]).unwrap_err();
    assert!(refused.contains("Network Port 2"), "{refused}");
}

/// An identity with no ports, and a silent client, tell the link of none.
#[test]
fn no_sc_port_means_nothing_to_compare() {
    assert!(check(&[]).unwrap().is_empty());
    let (_, _, prepared) = Node::builder(link()).silent_client().prepare().unwrap();
    assert!(prepared.link_node().sc_port_macs().is_empty());
}

/// The build over a loopback socket checks the identity as the dialling
/// links' builds do, and opens the link once it passes.
#[tokio::test]
async fn the_loopback_build_checks_the_identity() {
    async fn build(ports: &[NetworkPortEntry]) -> Result<(), String> {
        Node::builder(link())
            .device(identity(ports))
            .build()
            .await
            .map(drop)
            .map_err(|error| error.to_string())
    }
    let refused = build(&[NetworkPortEntry::sc(2, 20, [9; 6])])
        .await
        .unwrap_err();
    assert!(
        refused.contains(&format!("Network Port 2 {OTHER}")),
        "{refused}"
    );
    let refused = build(&[port(2, NetworkType::VIRTUAL, &VMAC)])
        .await
        .unwrap_err();
    assert!(refused.contains("Network Port 2 is VIRTUAL"), "{refused}");
    build(&[NetworkPortEntry::sc(2, 20, VMAC)]).await.unwrap();
}

/// A node built on an SC transport by hand, whose link names no VMAC
/// before it opens, is held to the same rule once the build has the
/// opened transport, before its link starts.
#[tokio::test]
async fn a_prebuilt_sc_transport_holds_its_identity_to_the_rule() {
    async fn build(ports: &[NetworkPortEntry]) -> String {
        let transport = ScTransport::new(LoopbackWebSocket::pair().0, VMAC).with_device_uuid(UUID);
        Node::builder(Prebuilt::new(transport))
            .device(identity(ports))
            .build()
            .await
            .map(drop)
            .expect_err("the identity is refused")
            .to_string()
    }
    let refused = build(&[NetworkPortEntry::sc(2, 20, [9; 6])]).await;
    assert!(
        refused.contains(&format!("Network Port 2 {OTHER}")),
        "{refused}"
    );
    let refused = build(&[port(2, NetworkType::VIRTUAL, &VMAC)]).await;
    assert!(refused.contains("Network Port 2 is VIRTUAL"), "{refused}");
}

/// Start a serving node with `ports` on `transport`, its server seated
/// on the node's link, and stop it again.
async fn serve<T: bacnet_transport::port::TransportPort + 'static>(
    transport: T,
    ports: &[NetworkPortEntry],
) -> Result<(), String> {
    let mut session = Node::builder(Prebuilt::new(transport))
        .device(identity(ports))
        .server(bacnet_server::server::BACnetServer::generic_builder())
        .build()
        .await
        .map_err(|error| error.to_string())?;
    session.start().await.map_err(|error| error.to_string())?;
    session
        .stop()
        .await
        .map(drop)
        .map_err(|error| error.to_string())
}

/// A BACnet/SC link whose VMAC changes once it is up, as a link's does when
/// a hub refuses a duplicate and the node draws another.
fn moving_link() -> bacnet_transport::test_transport::TestTransport {
    bacnet_transport::test_transport::TestTransport::builder()
        .data_link(bacnet_types::data_link::DataLink::Sc)
        .local_mac_until_started(&VMAC)
        .local_mac(&[9; 6])
        .build()
}

/// The node checks its identity against the VMAC it was configured
/// with, before its link starts; the server it seats on the running link
/// does not check again against the VMAC the connection ended up with.
#[tokio::test]
async fn a_seated_server_leaves_the_sc_ports_to_the_session() {
    serve(moving_link(), &[NetworkPortEntry::sc(2, 20, VMAC)])
        .await
        .unwrap();
    // The node's own check still refuses a port for another VMAC.
    let refused = serve(moving_link(), &[NetworkPortEntry::sc(2, 20, [9; 6])])
        .await
        .unwrap_err();
    assert!(
        refused.contains(&format!("Network Port 2 {OTHER}")),
        "{refused}"
    );
}

/// Serve `ports` from the application port of a router whose ports are a
/// B/IP link and a BACnet/SC link, and stop both.
async fn serve_on_router(ports: &[NetworkPortEntry]) -> Result<(), String> {
    use bacnet_network::router::{BACnetRouter, RouterApplicationPorts, RouterOptions, RouterPort};
    use bacnet_transport::port::TransportPort;
    use bacnet_types::data_link::DataLink;
    let link = |mac: u8, link: DataLink| {
        bacnet_transport::test_transport::TestTransport::builder()
            .local_mac(&[mac])
            .data_link(link)
            .build()
    };
    let started = BACnetRouter::start(
        vec![
            RouterPort::new(link(1, DataLink::Bip), 1),
            RouterPort::new(link(2, DataLink::Sc), 2),
        ],
        RouterOptions::new(),
    )
    .await
    .unwrap();
    let (mut router, RouterApplicationPorts { server, .. }, _) = started.into_application_ports();
    assert_eq!(server.data_link(), None);
    let result = serve(server, ports).await;
    let _ = router.stop().await;
    result
}

/// Beside a router's BACnet/SC port the node does not know that port's
/// VMAC, so it compares none, but a six-octet VIRTUAL entry is still taken
/// for an SC port declared the old way.
#[tokio::test]
async fn beside_a_router_s_sc_port_only_the_virtual_entry_is_refused() {
    serve_on_router(&[NetworkPortEntry::sc(2, 20, [9; 6])])
        .await
        .unwrap();
    let refused = serve_on_router(&[port(2, NetworkType::VIRTUAL, &VMAC)])
        .await
        .unwrap_err();
    assert!(refused.contains("Network Port 2 is VIRTUAL"), "{refused}");
}
