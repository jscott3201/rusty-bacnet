//! A node started over each link spec through the public API (#2617):
//! `Node::builder(link)` with a Device or as a silent client, on real
//! sockets and in-process links, so on real time. What each link gives the
//! node ([`Node::link`]), the address it took, and that a node dropped
//! without a stop frees its B/IP port.

use std::net::{Ipv4Addr, Ipv6Addr, UdpSocket};

use bacnet_endpoint::link::{Bip6Link, BipLink, MstpLink, ScSocketLink};
use bacnet_endpoint::{DeviceIdentity, NetworkPortEntry, Node};
use bacnet_transport::bip6::vmac_from_device_instance;
use bacnet_transport::mstp::LoopbackSerial;
use bacnet_transport::sc::LoopbackWebSocket;
use bacnet_types::error::Error;

fn identity(instance: u32) -> DeviceIdentity {
    DeviceIdentity::new(instance, 42).unwrap()
}

/// The UDP port a B/IP node's MAC names.
fn udp_port(mac: &[u8]) -> u16 {
    u16::from_be_bytes([mac[4], mac[5]])
}

/// A B/IP node with a Device starts on a port the system picks, with the
/// link's BVLC handles and frame tap. Dropped without a stop, it frees the
/// port: another socket binds it.
#[tokio::test]
async fn a_bip_node_starts_and_frees_its_port_when_dropped() {
    let link = BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::LOCALHOST);
    let node = Node::builder(link).device(identity(71)).start().await;
    let node = node.unwrap();
    assert!(node.is_running() && node.server().is_some());
    assert!(node.link().bip.is_some() && node.link().frame_tap.is_some());
    assert!(node.link().mstp.is_none() && node.link().sc.is_none());
    let port = udp_port(node.client().unwrap().local_mac());
    assert_ne!(port, 0);
    assert!(UdpSocket::bind((Ipv4Addr::LOCALHOST, port)).is_err());

    drop(node);
    let mut bound = UdpSocket::bind((Ipv4Addr::LOCALHOST, port));
    for _ in 0..10_000 {
        if bound.is_ok() {
            break;
        }
        tokio::task::yield_now().await;
        bound = UdpSocket::bind((Ipv4Addr::LOCALHOST, port));
    }
    bound.expect("the dropped node still holds its port");
}

/// On B/IPv6 a node with a Device takes the VMAC of its Device instance.
#[tokio::test]
async fn a_bip6_node_takes_its_instances_vmac() {
    let mut node = Node::builder(Bip6Link::new(Ipv6Addr::LOCALHOST, 0))
        .device(identity(77))
        .start()
        .await;
    let node = node.as_mut().unwrap();
    assert!(node.link().frame_tap.is_some() && node.link().bip.is_none());
    let expected = vmac_from_device_instance(77).unwrap();
    let vmac = node.client().unwrap().local_mac().to_vec();
    assert_eq!(vmac, expected.octets());
    node.stop().await.unwrap();
}

/// On B/IPv6 a silent client, which has no Device instance, takes a random
/// VMAC. A random VMAC must pass the multicast collision probe at start
/// (U.5), which Linux loopback can't carry (the send fails with
/// ENETUNREACH), so this runs elsewhere; `link_spec_tests` checks on every
/// platform that a silent node leaves the transport no instance.
#[cfg(not(target_os = "linux"))]
#[tokio::test]
async fn a_silent_bip6_node_takes_a_random_vmac() {
    let mut silent = Vec::new();
    for _ in 0..2 {
        let mut node = Node::builder(Bip6Link::new(Ipv6Addr::LOCALHOST, 0))
            .silent_client()
            .start()
            .await
            .unwrap();
        assert!(node.server().is_none());
        let vmac = node.client().unwrap().local_mac().to_vec();
        assert_eq!(vmac.len(), 3);
        assert_ne!(vmac, [0; 3], "no VMAC was taken");
        silent.push(vmac);
        node.stop().await.unwrap();
    }
    assert_ne!(silent[0], silent[1], "a silent node's VMAC is random");
}

/// An MS/TP node starts on its station, with the MAC's diagnostics, as a
/// Device and as a silent client.
#[tokio::test]
async fn an_mstp_node_starts_on_its_station() {
    // The far end of each line stays open: a closed line ends the node.
    let (serial, _far) = LoopbackSerial::pair();
    let link = MstpLink::new(serial, 3);
    let mut node = Node::builder(link)
        .device(identity(73))
        .start()
        .await
        .unwrap();
    assert!(node.link().mstp.is_some() && node.link().bip.is_none());
    assert_eq!(node.client().unwrap().local_mac(), [3]);
    node.stop().await.unwrap();

    let (serial, _far) = LoopbackSerial::pair();
    let link = MstpLink::new(serial, 4);
    let mut silent = Node::builder(link).silent_client().start().await.unwrap();
    assert!(silent.server().is_none() && silent.link().mstp.is_some());
    silent.stop().await.unwrap();
}

/// A BACnet/SC node over a given socket builds with the link's monitor.
/// Its identity is held to the link before anything is opened: the
/// Device_UUID and the BACnet/SC port's VMAC are the link's.
#[tokio::test]
async fn an_sc_socket_node_builds_and_its_identity_is_held_to_the_link() {
    let vmac = [0x02, 0, 0, 0, 0, 0x41];
    let uuid = [0x41; 16];
    let link = || ScSocketLink::new(LoopbackWebSocket::pair().0, vmac, uuid);
    let ported = |vmac| {
        let port = NetworkPortEntry::sc(2, 77, vmac);
        let identity = identity(74).with_device_uuid(uuid);
        identity.with_network_port(port).unwrap()
    };
    let node = Node::builder(link()).device(ported(vmac)).build().await;
    let node = node.unwrap();
    assert!(node.can_start() && node.link().sc.is_some());
    let silent = Node::builder(link()).silent_client().build().await.unwrap();
    assert!(silent.link().sc.is_some());

    let refusals = [
        ported([0x02, 0, 0, 0, 0, 0x42]),
        identity(74).with_device_uuid([0x42; 16]),
    ];
    for identity in refusals {
        let refused = Node::builder(link()).device(identity).build().await;
        let refused = refused.err().expect("the identity is not the link's");
        assert!(
            matches!(refused.error(), Error::InvalidConfig(_)),
            "{refused}"
        );
    }
}

/// A BACnet/SC node dials its hub in `build()`, starts, and answers a
/// client on the same hub.
#[cfg(feature = "sc-tls")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sc_a_hub_node_dials_in_build_and_serves() {
    use bacnet_client::client::BACnetClient;
    use bacnet_endpoint::link::ScHubLink;
    use bacnet_test_pki::{Ca, Spec};
    use bacnet_transport::sc::ScHubDialer;
    use bacnet_transport::sc_hub::{ScHub, ScHubTlsConfig};
    use bacnet_transport::sc_tls::ScNodeTlsConfig;
    use bacnet_types::enums::{ObjectType, PropertyIdentifier};
    use bacnet_types::primitives::ObjectIdentifier;
    use std::time::Duration;

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let ca = Ca::new();
    let leaf = |name: &str| ca.leaf(Spec::names(["localhost"]).common_name(name));
    let (node_leaf, hub_leaf) = (leaf("node"), leaf("hub"));
    let tls = ScNodeTlsConfig::from_der(vec![ca.der()], node_leaf.chain(), node_leaf.key().der());
    let tls = tls.unwrap();
    let hub_tls = ScHubTlsConfig::from_der(vec![ca.der()], hub_leaf.chain(), hub_leaf.key().der());
    let hub = ScHub::start("127.0.0.1:0", hub_tls.unwrap(), [0x10; 6], [1; 16]);
    let mut hub = hub.await.unwrap();
    let url = format!("wss://localhost:{}", hub.local_addr().unwrap().port());

    let vmac = [0x02, 0, 0, 0, 0, 0x51];
    let uuid = [0x51; 16];
    let identity = identity(75).with_device_uuid(uuid);
    let identity = identity.with_sc_port(2, 77, vmac).unwrap();
    let link = ScHubLink::new(ScHubDialer::new(&url, tls.clone()), vmac, uuid);
    let mut node = Node::builder(link).device(identity).build().await.unwrap();
    assert!(node.can_start() && node.link().sc.is_some());
    node.start().await.unwrap();

    let client = BACnetClient::sc_builder().hub_url(&url).tls_config(tls);
    let client = client
        .vmac([0x02, 0, 0, 0, 0, 0x52])
        .device_uuid([0x52; 16]);
    let (client, _events) = client.build_with_events().await.unwrap();
    let device = ObjectIdentifier::new(ObjectType::DEVICE, 75).unwrap();
    let read = client.read_property(&vmac, device, PropertyIdentifier::OBJECT_NAME, None);
    let read = tokio::time::timeout(Duration::from_secs(30), read).await;
    read.expect("the read hung").expect("the node answers");
    client.stop().await.unwrap();
    node.stop().await.unwrap();
    hub.stop().await;
}
