//! A node over a B/IP link hands the link's settings to its transport and
//! reports the transport's registration (#938, #1538, #2307, #2366).

use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use bacnet_test_support::{bounded_for, wait_until};
use bacnet_transport::bbmd_lookup::BbmdResolver;
use bacnet_transport::bip::{
    BipMode, ForeignDeviceConfig, ForeignRegistrationOutcome, ForeignRegistrationSnapshot,
};
use bacnet_transport::bvll::BvlcResultCode;
use bacnet_transport::link::{BipLink, LinkNode, Prebuilt};
use bacnet_types::error::Error;

use crate::node::Node;

/// How long a registration may take to reach its BBMD (#2917): under the
/// resend of an unanswered one (the 3 s BVLC timeout, then as long again),
/// which could stand in for a registration the link failed to send.
const UNDER_THE_REGISTRATION_RESEND: Duration = Duration::from_secs(5);

/// The link hands `share_port_by_address` to its transport, which
/// refuses it without an explicit interface (#1538).
#[tokio::test]
async fn the_builder_shares_the_port_by_address_only_with_an_address() {
    let mut endpoint = Node::builder(
        BipLink::new(Ipv4Addr::UNSPECIFIED, 0xBAC0, Ipv4Addr::BROADCAST)
            .share_port_by_address(true),
    )
    .silent_client()
    .build()
    .await
    .unwrap();
    let Err(Error::Transport(refused)) = endpoint.start().await.map_err(Error::from) else {
        panic!("start must refuse");
    };
    assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput);
}

/// With port 0 the node opens a port on its interface address, and reports it
/// (#3153).
#[tokio::test]
async fn the_builder_shares_a_port_the_system_picks_by_address() {
    let local = Ipv4Addr::LOCALHOST;
    let mut endpoint = Node::builder(BipLink::new(local, 0, local).share_port_by_address(true))
        .silent_client()
        .build()
        .await
        .unwrap();
    endpoint.start().await.unwrap();
    let address = endpoint.bip_local_address().unwrap();
    assert_eq!(*address.ip(), local);
    // A plain bind of the address is refused, so the node holds that port.
    let taken = std::net::UdpSocket::bind(address).unwrap_err();
    assert!(
        address.port() != 0 && taken.raw_os_error().is_some(),
        "{address}: {taken}"
    );
    endpoint.stop().await.unwrap();
}

/// The link hands `share_wildcard_port` to its transport (#2366): on
/// a port another socket holds, a claiming transport's error names the
/// opt-in, and a sharing one's says the port can't be shared. Windows
/// decides a sharing bind beside a socket that set no options by the two
/// sockets' accounts (Microsoft's SO_REUSEADDR table), so only the
/// claiming case runs there.
#[tokio::test]
async fn the_builder_hands_its_wildcard_sharing_choice_to_the_transport() {
    let holder = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    let port = holder.local_addr().unwrap().port();
    for (share, says) in [(false, "share_wildcard_port"), (true, "can't be shared")] {
        if share && cfg!(windows) {
            continue;
        }
        let mut endpoint = Node::builder(
            BipLink::new(Ipv4Addr::LOCALHOST, port, Ipv4Addr::BROADCAST).share_wildcard_port(share),
        )
        .silent_client()
        .build()
        .await
        .unwrap();
        let Err(Error::Transport(refused)) = endpoint.start().await.map_err(Error::from) else {
            panic!("start must fail on a held port (share: {share})");
        };
        assert!(refused.to_string().contains(says), "{refused}");
    }
}

/// The node's B/IP registration status, from its link's handles.
fn registration<T>(node: &Node<T>) -> ForeignRegistrationSnapshot
where
    T: bacnet_transport::port::TransportPort + 'static,
{
    let bip = node.link().bip.as_ref().expect("a B/IP link's handles");
    bip.status.snapshot().foreign_registration
}

/// The node reports its transport's registration (#938) while it
/// runs, a BBMD's refusal included, and the totals after stop.
#[tokio::test]
async fn the_node_reports_a_refused_foreign_registration() {
    let bbmd = tokio::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let mut endpoint = Node::builder(
        BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST).mode(BipMode::Foreign(
            ForeignDeviceConfig {
                bbmd: (Ipv4Addr::LOCALHOST, bbmd.local_addr().unwrap().port()).into(),
                renewal_interval: None,
                ttl: 60,
            },
        )),
    )
    .silent_client()
    .build()
    .await
    .unwrap();
    assert_eq!(registration(&endpoint).attempts, 0);
    endpoint.start().await.unwrap();
    let mut packet = [0; 64];
    let (len, from) = bbmd.recv_from(&mut packet).await.unwrap();
    assert_eq!(&packet[..len], &[0x81, 5, 0, 6, 0, 60]);
    bbmd.send_to(&[0x81, 0, 0, 6, 0, 0x30], from).await.unwrap();
    wait_until("the refusal to reach the node's status", async || {
        registration(&endpoint).refused != 0
    })
    .await;
    let snapshot = registration(&endpoint);
    assert!(!snapshot.registered);
    assert_eq!(
        snapshot.last_result,
        Some(BvlcResultCode::REGISTER_FOREIGN_DEVICE_NAK)
    );
    assert_eq!(
        snapshot.last_outcome,
        Some(ForeignRegistrationOutcome::Refused)
    );
    endpoint.stop().await.unwrap();
    let snapshot = registration(&endpoint);
    assert_eq!((snapshot.refused, snapshot.last_outcome), (1, None));
}

/// A resolver that answers every name with loopback.
struct Loopback;

impl BbmdResolver for Loopback {
    fn resolve(&self, _host: &str) -> bacnet_transport::bbmd_lookup::BbmdLookup {
        Box::pin(async { Ok(vec![Ipv4Addr::LOCALHOST.into()]) })
    }
}

/// The link hands its transport the BBMD resolver and the release of
/// the BBMD a move leaves (#2307): a host name activated on the port
/// moves the device to the BBMD the resolver names, and the BBMD it left
/// is asked to delete its entry.
#[tokio::test]
async fn the_builder_hands_the_transport_its_resolver_and_release() {
    use bacnet_transport::port::TransportPort;
    use bacnet_types::bip_port::{BipPortMode, ForeignDeviceChanges};
    use bacnet_types::constructed::{BACnetHostAddress, BACnetHostNPort};
    let socket = || tokio::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0));
    let (old, new) = (socket().await.unwrap(), socket().await.unwrap());
    let mut transport = BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST)
        .mode(BipMode::Foreign(ForeignDeviceConfig {
            bbmd: (Ipv4Addr::LOCALHOST, old.local_addr().unwrap().port()).into(),
            renewal_interval: None,
            ttl: 60,
        }))
        .release_previous_bbmd(true)
        .bbmd_resolver(Arc::new(Loopback))
        .open_now(LinkNode::silent())
        .unwrap()
        .transport;
    let _rx = transport.start().await.unwrap();
    let mut packet = [0; 64];
    let mut next = async |peer: &tokio::net::UdpSocket| {
        let (len, _) = bounded_for(UNDER_THE_REGISTRATION_RESEND, peer.recv_from(&mut packet))
            .await
            .unwrap();
        packet[..len].to_vec()
    };
    assert_eq!(next(&old).await, [0x81, 5, 0, 6, 0, 60]);
    let Some(BipPortMode::Foreign { registration }) = transport.bip_port().map(|port| port.mode)
    else {
        panic!("a foreign device's port");
    };
    let mut changes = ForeignDeviceChanges::default();
    changes.bbmd = Some(BACnetHostNPort {
        host: BACnetHostAddress::Name("bbmd.test".into()),
        port: new.local_addr().unwrap().port(),
    });
    registration.activate(&changes).unwrap();
    assert_eq!(next(&new).await, [0x81, 5, 0, 6, 0, 60]);
    let mut release = vec![0x81, 0x08, 0, 10];
    release.extend_from_slice(transport.local_mac());
    assert_eq!(next(&old).await, release);
    transport.stop().await.unwrap();
}

/// Only a node on a B/IP link has a registration to report.
#[tokio::test]
async fn a_node_built_without_the_builder_reports_none() {
    let (transport, _peer) = bacnet_transport::loopback::LoopbackTransport::pair(vec![1], vec![2]);
    let node = Node::builder(Prebuilt::new(transport))
        .device(crate::DeviceIdentity::new(1, 42).unwrap())
        .server(crate::read_only_server())
        .build()
        .await
        .unwrap();
    assert!(node.link().bip.is_none());
}
