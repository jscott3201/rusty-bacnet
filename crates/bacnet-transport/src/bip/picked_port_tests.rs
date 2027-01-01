//! A transport that shares its port by address and asks for port 0 (#3153):
//! the OS picks the port, and unicast is taken on the interface address only.

use super::*;
use bacnet_test_support::bounded;
#[cfg(unix)]
use socket::{BEFORE_LISTENER, PORT_TRIES, SocketRole};
use std::net::SocketAddr;

/// A transport on `ip` that shares its port by address, on port 0.
fn on_any_port(ip: Ipv4Addr, broadcast: Ipv4Addr) -> BipTransport {
    let mut transport = BipTransport::new(ip, 0, broadcast);
    transport.set_share_port_by_address(true);
    transport
}

async fn started(mut transport: BipTransport) -> Node {
    let rx = transport.start().await.unwrap();
    Node { transport, rx }
}

/// The address the transport's own socket is bound to.
fn bound_to(transport: &BipTransport) -> SocketAddr {
    transport.socket().unwrap().local_addr().unwrap()
}

/// Two transports on 127.0.0.1 start at once: each gets a port of its own,
/// reports it wherever a requested port shows, and hears only what is sent
/// to it.
///
/// Their broadcast address is their own address, so an Original-Broadcast
/// sent there is unicast on the wire. Linux and macOS report only the
/// destination, which is the broadcast address, and it is handed up. Windows
/// says besides whether a datagram came as a broadcast (`MSG_BCAST` of
/// `WSARecvMsg`), and this one didn't, so it is dropped, and counted, as any
/// broadcast function sent by unicast is.
#[tokio::test]
async fn two_transports_on_one_address_each_get_a_port_of_their_own() {
    let local = Ipv4Addr::LOCALHOST;
    let mut nodes: [Node; 2] = tokio::join!(
        started(on_any_port(local, local)),
        started(on_any_port(local, local))
    )
    .into();
    let ports = [nodes[0].address().port(), nodes[1].address().port()];
    assert_ne!(ports[0], ports[1]);
    let peer = UdpSocket::bind((local, 0)).await.unwrap();
    let peer_port = peer.local_addr().unwrap().port();
    let broadcast = (BvlcFunction::ORIGINAL_BROADCAST_NPDU, 0x20, true);
    let unicast = (BvlcFunction::ORIGINAL_UNICAST_NPDU, 0x10, false);

    // The mark tells the two transports' datagrams apart.
    for (i, (node, port)) in (0..).zip(nodes.iter().zip(ports)) {
        assert_ne!(port, 0);
        let own = SocketAddrV4::new(local, port);
        assert_eq!(bound_to(&node.transport), SocketAddr::V4(own));
        assert_eq!(node.address(), own);
        assert_eq!(node.transport.bip_port().unwrap().endpoint, own);
        assert_eq!(node.transport.bip_broadcast_endpoint(), Some(own));
        // The unicast goes last: once it is handed up, the broadcast before
        // it was handed up or dropped.
        for (function, kind, _) in [broadcast, unicast] {
            let datagram = frame(function, &npdu(kind + i));
            peer.send_to(&datagram, own).await.unwrap();
        }
        let to = encode_bip_mac(local.octets(), peer_port);
        node.transport
            .send_unicast(&npdu(0x30 + i), &to)
            .await
            .unwrap();
        let mut buf = [0; 64];
        let (_, from) = bounded(peer.recv_from(&mut buf)).await.unwrap();
        assert_eq!(from, SocketAddr::V4(own));
    }
    let os_reports_broadcasts = cfg!(windows);
    let handed_up = if os_reports_broadcasts {
        vec![unicast]
    } else {
        vec![broadcast, unicast]
    };
    for (i, node) in (0..).zip(&mut nodes) {
        for &(function, kind, group) in &handed_up {
            let expected = format!("transport {i}'s {function:?} marked {:#04x}", kind + i);
            let received = node.next_of(&expected).await;
            assert_eq!(received.npdu.as_ref(), npdu(kind + i), "{expected}");
            assert_eq!(received.link_layer_group, group, "{expected}");
        }
        assert!(node.rx.try_recv().is_err(), "transport {i} heard more");
        let counted = ReceiveCounters {
            destination_mismatch: u64::from(os_reports_broadcasts),
            ..Default::default()
        };
        assert_eq!(node.transport.receive_counters(), counted, "transport {i}");
        node.transport.stop().await.unwrap();
    }
}

/// A subnet broadcast reaches a transport on the port the OS picked, on
/// every OS. Skipped where a requested port's test is.
#[tokio::test]
async fn a_subnet_broadcast_reaches_a_picked_port() {
    let (route, subnet) = match route_and_subnet() {
        Ok(addresses) => addresses,
        Err(why) => return eprintln!("skipped: {why}"),
    };
    let node = started(on_any_port(route, subnet)).await;
    takes_a_subnet_broadcast(node, subnet).await;
}

/// Broadcasts to the subnet and to 255.255.255.255 reach the listeners on
/// the port the OS picked. Only Linux carries them on loopback.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_listeners_bind_the_picked_port() {
    let subnet = Ipv4Addr::new(127, 255, 255, 255);
    let mut node = started(on_any_port(Ipv4Addr::LOCALHOST, subnet)).await;
    let port = node.address().port();
    let peer = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    peer.set_broadcast(true).unwrap();
    for (tag, to) in [(1, subnet), (2, Ipv4Addr::BROADCAST)] {
        let broadcast = frame(BvlcFunction::ORIGINAL_BROADCAST_NPDU, &npdu(tag));
        peer.send_to(&broadcast, (to, port)).await.unwrap();
        let received = node.next().await;
        assert_eq!(received.npdu.as_ref(), npdu(tag), "to {to}");
        assert!(received.link_layer_group);
    }
    node.transport.stop().await.unwrap();
}

/// The port is open on the interface address alone: another program binds it
/// on another loopback address, with no option set, and gets what is sent
/// there. Linux only: macOS assigns loopback no second address, and its
/// wildcard listener refuses a bind that sets no option; Windows isn't
/// relied on to carry traffic between two loopback addresses.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_picked_port_is_free_on_another_address() {
    let mut node = started(on_any_port(Ipv4Addr::LOCALHOST, Ipv4Addr::BROADCAST)).await;
    let elsewhere = SocketAddrV4::new(Ipv4Addr::new(127, 0, 0, 2), node.address().port());
    let peer = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();

    // With no socket there, the kernel says so: nothing holds the port on
    // the wildcard address.
    let probe = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    probe.connect(elsewhere).await.unwrap();
    let stray = frame(BvlcFunction::ORIGINAL_UNICAST_NPDU, &npdu(1));
    probe.send(&stray).await.unwrap();
    let refused = bounded(probe.recv(&mut [0; 64])).await.unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::ConnectionRefused);

    let other = UdpSocket::bind(elsewhere).await.unwrap();
    peer.send_to(&stray, elsewhere).await.unwrap();
    let mut buf = [0; 64];
    let (len, _) = bounded(other.recv_from(&mut buf)).await.unwrap();
    assert_eq!(buf[..len], stray[..]);

    // The next NPDU the transport hands up is the one sent to it afterwards.
    let own = frame(BvlcFunction::ORIGINAL_UNICAST_NPDU, &npdu(2));
    peer.send_to(&own, node.address()).await.unwrap();
    assert_eq!(node.next().await.npdu.as_ref(), npdu(2));
    node.transport.stop().await.unwrap();
}

/// A restart binds the port the first start was given, on the interface
/// address again. Another process can take it while the transport is stopped
/// (see `restart`), so a lost port starts over.
#[tokio::test]
async fn a_restart_keeps_the_picked_port_on_its_address() {
    for attempt in 1..=ATTEMPTS {
        let mut transport = on_any_port(Ipv4Addr::LOCALHOST, Ipv4Addr::BROADCAST);
        let _rx = transport.start().await.unwrap();
        let first = bound_to(&transport);
        assert_eq!(first.ip(), Ipv4Addr::LOCALHOST);
        transport.stop().await.unwrap();
        let Some(again) = crate::port_ownership::restart(&mut transport, attempt).await else {
            continue;
        };
        let _rx = again.unwrap();
        assert_eq!(bound_to(&transport), first);
        transport.stop().await.unwrap();
        return;
    }
}

/// The check before a start takes what the start does, and changes nothing.
#[tokio::test]
async fn check_bind_accepts_port_zero_by_address() {
    let transport = on_any_port(Ipv4Addr::LOCALHOST, Ipv4Addr::BROADCAST);
    transport.check_bind().unwrap();
    assert_eq!(transport.port, 0);
}

/// Without an explicit interface, port 0 is refused at start as a requested
/// port is, and the text doesn't ask for a port.
#[tokio::test]
async fn port_zero_by_address_still_needs_an_interface() {
    let mut transport = on_any_port(Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST);
    let Err(Error::Transport(refused)) = transport.start().await else {
        panic!("start must refuse");
    };
    assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput);
    let shown = refused.to_string();
    assert!(shown.contains("explicit interface address"), "{shown}");
    assert!(!shown.contains("nonzero"), "{shown}");
}

/// A B/IP-M node can't share its port by address on port 0 either, with a
/// group on a port of its own, which Windows doesn't have.
#[cfg(unix)]
#[tokio::test]
async fn a_multicast_node_on_port_zero_is_still_refused() {
    let group = BipMulticast::new(Ipv4Addr::new(239, 255, 94, 7)).unwrap();
    let mut transport = on_any_port(Ipv4Addr::LOCALHOST, Ipv4Addr::BROADCAST);
    transport
        .set_multicast(Some(group.with_port(47809).unwrap()))
        .unwrap();
    for refused in [transport.check_bind().err(), transport.start().await.err()] {
        let shown = refused.expect("refused").to_string();
        assert!(shown.contains("can't also share its port"), "{shown}");
    }
}

/// Another program's socket where a listener is about to bind, with the
/// options that let it take the address beside the transport's own socket
/// and still refuse the listener: none on Linux, where the listener shares
/// with `SO_REUSEADDR`, and `SO_REUSEADDR` alone on macOS and the BSDs,
/// where it also needs `SO_REUSEPORT`.
#[cfg(unix)]
fn holder(listener: SocketAddrV4) -> socket2::Socket {
    let role = if cfg!(any(target_os = "linux", target_os = "android")) {
        SocketRole::ClaimedWildcard
    } else {
        SocketRole::SharedWildcard
    };
    let socket = udp_socket(role).unwrap();
    socket.bind(&listener.into()).unwrap();
    socket
}

/// Have another socket take the address of each of the next `count`
/// listeners just before it binds, and return the ports seen so far. As the
/// bind of a new port begins, every port tried before it must still be held
/// on 127.0.0.1, or the OS could pick it again.
#[cfg(unix)]
fn hold_the_next_listeners(count: usize) -> std::rc::Rc<std::cell::RefCell<Vec<u16>>> {
    let ports = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = std::rc::Rc::clone(&ports);
    let mut holders = Vec::new();
    BEFORE_LISTENER.set(Some(Box::new(move |listener: SocketAddrV4| {
        let mut seen = seen.borrow_mut();
        for &port in seen.iter() {
            let again = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, port));
            assert!(again.is_err(), "port {port} was let go of");
        }
        seen.push(listener.port());
        if holders.len() < count {
            holders.push(holder(listener));
        }
    })));
    ports
}

/// A listener whose address another socket holds makes the start take
/// another port, which is the one the transport reports.
#[cfg(unix)]
#[tokio::test]
async fn a_held_listener_address_makes_the_start_take_another_port() {
    let ports = hold_the_next_listeners(1);
    let mut node = started(on_any_port(Ipv4Addr::LOCALHOST, Ipv4Addr::BROADCAST)).await;
    BEFORE_LISTENER.set(None);
    let ports = ports.take();
    assert_eq!(ports.len(), 2, "{ports:?}");
    assert_ne!(ports[0], ports[1]);
    assert_eq!(node.address().port(), ports[1]);
    let peer = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let unicast = frame(BvlcFunction::ORIGINAL_UNICAST_NPDU, &npdu(1));
    peer.send_to(&unicast, node.address()).await.unwrap();
    assert_eq!(node.next().await.npdu.as_ref(), npdu(1));
    // The port that failed is free again on the interface address: nothing
    // of the refused try is left. macOS and the BSDs refuse the plain bind
    // beside the holder's wildcard socket.
    #[cfg(target_os = "linux")]
    std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, ports[0])).unwrap();
    node.transport.stop().await.unwrap();
}

/// When every port's listener is refused, the start gives up after
/// [`PORT_TRIES`] ports, says so, and keeps the OS error.
#[cfg(unix)]
#[tokio::test]
async fn a_start_gives_up_after_a_bounded_number_of_ports() {
    let ports = hold_the_next_listeners(usize::MAX);
    let mut transport = on_any_port(Ipv4Addr::LOCALHOST, Ipv4Addr::BROADCAST);
    let Err(Error::Transport(refused)) = transport.start().await else {
        panic!("every listener's address is held");
    };
    let mut tried = ports.take();
    assert_eq!(tried.len(), PORT_TRIES);
    tried.sort_unstable();
    tried.dedup();
    assert_eq!(tried.len(), PORT_TRIES, "a port was tried twice");
    let shown = refused.to_string();
    assert!(shown.contains("found no free UDP port"), "{shown}");
    assert!(shown.contains(&format!("{PORT_TRIES} tries")), "{shown}");
    assert_eq!(refused.kind(), std::io::ErrorKind::AddrInUse);
    assert!(crate::port_ownership::lost_to_another_socket(&refused));
    // The transport can start once ports are free again.
    BEFORE_LISTENER.set(None);
    let node = started(transport).await;
    assert_ne!(node.address().port(), 0);
    node.transport.stop().await.unwrap();
}

/// Only a held port is tried elsewhere: a listener that can't bind for
/// another reason ends the start on the first port, with its own error. The
/// broadcast address is one no interface has, and no netmask is known to
/// refuse it by. Linux only: elsewhere no listener binds that address.
#[cfg(target_os = "linux")]
#[test]
fn a_listener_refused_for_another_reason_is_not_retried() {
    let ports = hold_the_next_listeners(0);
    let broadcast = Ipv4Addr::new(198, 51, 100, 255);
    let plan = on_any_port(Ipv4Addr::LOCALHOST, broadcast).bind_plan();
    let refused = socket::bind(plan).err().expect("no interface has it");
    assert_eq!(ports.take().len(), 1);
    assert_eq!(refused.kind(), std::io::ErrorKind::AddrNotAvailable);
    let shown = refused.to_string();
    assert!(
        shown.contains("could not bind the B/IP broadcast listener"),
        "{shown}"
    );
}

/// A requested port isn't swapped for another: its listener's refusal is the
/// start's, on the first try.
#[cfg(unix)]
#[tokio::test]
async fn a_requested_port_is_not_tried_elsewhere() {
    let port = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let ports = hold_the_next_listeners(usize::MAX);
    let mut transport = BipTransport::new(Ipv4Addr::LOCALHOST, port, Ipv4Addr::BROADCAST);
    transport.set_share_port_by_address(true);
    let Err(Error::Transport(refused)) = transport.start().await else {
        panic!("the listener's address is held");
    };
    // Another process can have taken the freed port before the address
    // socket; the refusal is then that bind's.
    assert!(ports.take().len() <= 1);
    assert!(crate::port_ownership::lost_to_another_socket(&refused));
}
