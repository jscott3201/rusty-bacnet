//! What a table read's done callback does by itself.

use super::*;
use bacnet_transport::bip::BipTransport;
use bacnet_transport::port::TransportPort;
use std::net::{Ipv4Addr, SocketAddr};
use tokio::net::UdpSocket;

/// The callback frees the request while the read's Rust future is still
/// alive, as an aborted task's is until a runtime thread drops it. No new
/// table read helps here: this one goes through the transport, not through
/// `begin`, which would give the first one up itself.
#[tokio::test]
async fn the_done_callback_frees_the_request_before_the_read_is_dropped() {
    let peer = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let SocketAddr::V4(address) = peer.local_addr().unwrap() else {
        panic!("an IPv4 socket has an IPv4 address");
    };
    let mut mac = [0; 6];
    mac[..4].copy_from_slice(&address.ip().octets());
    mac[4..].copy_from_slice(&address.port().to_be_bytes());
    let mut transport = BipTransport::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::LOCALHOST);
    let _received = transport.start().await.unwrap();
    let reader = transport.bvlc_table_reader();
    let mut datagram = [0; 16];

    let give_up = BvlcGiveUp::default();
    let cancelled = reader.with_give_up(&give_up);
    let first = cancelled.read_fdt(&mac);
    tokio::pin!(first);
    tokio::select! {
        result = &mut first => panic!("the read ended unanswered: {result:?}"),
        sent = peer.recv_from(&mut datagram) => assert_eq!(sent.unwrap().0, 4),
    }
    let reads = TableReads::default();
    reads.on_done((Table::Fdt, mac), 1, give_up)();

    let second = reader.read_fdt(&mac);
    tokio::pin!(second);
    let source = tokio::select! {
        result = &mut second => panic!("the second read didn't go out: {result:?}"),
        sent = peer.recv_from(&mut datagram) => sent.unwrap().1,
    };
    peer.send_to(&[0x81, 0x07, 0x00, 0x04], source)
        .await
        .unwrap();
    assert!(second.await.unwrap().is_empty());
    let error = first.await.unwrap_err().to_string();
    assert!(error.contains("given up"), "{error}");
    transport.stop().await.unwrap();
}
