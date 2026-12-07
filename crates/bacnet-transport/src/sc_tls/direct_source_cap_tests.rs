//! The direct listener's cap on pending handshakes per source address
//! (#2914), which applies always, unlike the hub's, over real TLS on
//! loopback. As in the hub's tests, a flooding
//! source's sockets are bound first and their ports aliased to a
//! documentation address in the listener's table, since macOS has only
//! 127.0.0.1 until an alias is added; every other peer stays 127.0.0.1.
use super::super::direct_accept_tests::TestCa;
use super::super::{DIRECT_ACCEPT_MAX_HANDSHAKES_PER_SOURCE, DirectAcceptConfig, DirectListener};
use crate::sc::{ScConnection, WebSocketPort};
use crate::sc_frame::{ScFunction, ScMessage, decode_sc_message, encode_sc_message};
use crate::sc_tls::TlsWebSocket;

use std::net::IpAddr;
use std::time::Duration;

use bytes::BytesMut;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};

const FLOODER: &str = "192.0.2.66";

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

async fn start(
    ca: &TestCa,
    configure: impl FnOnce(DirectAcceptConfig) -> DirectAcceptConfig,
) -> DirectListener {
    let config = DirectAcceptConfig::new(
        "127.0.0.1:0".parse().unwrap(),
        [0xAA; 6],
        [9; 16],
        ca.node_config(vec!["localhost".into(), "127.0.0.1".into()]),
    );
    DirectListener::start(configure(config)).await.unwrap().0
}

/// Wait, on the wall clock so a paused Tokio clock stays put, until
/// `predicate` holds.
async fn until(predicate: impl Fn() -> bool) {
    let started = std::time::Instant::now();
    while !predicate() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "loopback did not settle"
        );
        tokio::task::yield_now().await;
    }
}

/// A TCP connection the listener counts as one from `source`.
async fn aliased(listener: &DirectListener, source: IpAddr) -> TcpStream {
    let socket = TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let port = socket.local_addr().unwrap().port();
    listener.pending.alias(port, source);
    socket.connect(listener.local_addr()).await.unwrap()
}

/// Open `count` connections from `source` that never send a ClientHello,
/// each seen pending before the next.
async fn stall(listener: &DirectListener, source: IpAddr, count: usize) -> Vec<TcpStream> {
    let mut stalled = Vec::new();
    for _ in 0..count {
        let pending = listener.pending.total() + 1;
        stalled.push(aliased(listener, source).await);
        until(|| listener.pending.total() == pending).await;
    }
    stalled
}

/// The listener drops the connection at accept: the peer reads its end.
async fn assert_refused(mut tcp: TcpStream) {
    let started = std::time::Instant::now();
    let mut read = Box::pin(async move { tcp.read(&mut [0; 1]).await });
    let result = loop {
        if let std::task::Poll::Ready(result) = futures_util::poll!(&mut read) {
            break result;
        }
        assert!(started.elapsed() < Duration::from_secs(5), "not refused");
        tokio::task::yield_now().await;
    };
    assert!(matches!(result, Ok(0) | Err(_)), "{result:?}");
}

/// A peer from loopback that completes TLS, the upgrade and the Connect
/// exchange as `vmac`: the listener's reply.
async fn connect(
    listener: &DirectListener,
    ca: &TestCa,
    vmac: [u8; 6],
) -> (TlsWebSocket, ScMessage) {
    let url = format!(
        "wss://localhost:{}/.bacnet/sc",
        listener.local_addr().port()
    );
    let ws = tokio::time::timeout(
        Duration::from_secs(5),
        TlsWebSocket::connect_direct(&url, ca.node_config(vec!["node".into()])),
    )
    .await
    .unwrap()
    .unwrap();
    let request = ScConnection::new(vmac, [vmac[0]; 16]).build_connect_request();
    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &request);
    ws.send(buf.freeze()).await.unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(5), ws.recv())
        .await
        .unwrap()
        .unwrap();
    (ws, decode_sc_message(&reply).unwrap())
}

#[tokio::test]
async fn a_source_at_its_cap_cannot_stop_another_sources_handshake() {
    let ca = TestCa::generate();
    let mut listener = start(&ca, |config| config).await;
    assert_eq!(DIRECT_ACCEPT_MAX_HANDSHAKES_PER_SOURCE, 4);
    let _stalled = stall(
        &listener,
        ip(FLOODER),
        DIRECT_ACCEPT_MAX_HANDSHAKES_PER_SOURCE,
    )
    .await;
    // The source's next connection is dropped at accept, whatever its port,
    // though 12 of the 16 pending slots are free: the cap is hard here.
    assert_refused(aliased(&listener, ip(FLOODER)).await).await;
    assert_eq!(
        listener.pending.total(),
        DIRECT_ACCEPT_MAX_HANDSHAKES_PER_SOURCE
    );
    // Another source still completes its handshake.
    let (_peer, reply) = connect(&listener, &ca, [0x22; 6]).await;
    assert_eq!(reply.function, ScFunction::ConnectAccept);
    assert_eq!(
        listener.pending.total(),
        DIRECT_ACCEPT_MAX_HANDSHAKES_PER_SOURCE
    );
    listener.stop().await;
    until(|| listener.pending.total() == 0).await;
}

#[tokio::test]
async fn the_cap_frees_its_slots_however_handshakes_end() {
    let ca = TestCa::generate();
    let listener = start(&ca, |config| {
        config
            .with_max_handshakes_per_source(2)
            .with_connect_timeout(Duration::from_secs(10))
    })
    .await;
    let flooder = ip(FLOODER);

    // A failed TLS handshake gives its slot back.
    let stalled = stall(&listener, flooder, 2).await;
    assert_refused(aliased(&listener, flooder).await).await;
    for mut tcp in stalled {
        tcp.write_all(b"not a TLS record").await.unwrap();
    }
    until(|| listener.pending.total() == 0).await;

    // So does an expired one.
    let stalled = stall(&listener, flooder, 2).await;
    assert_refused(aliased(&listener, flooder).await).await;
    // The accept loop sets each connection's TLS deadline as it admits it,
    // which `stall` saw, so the advance passes it whether or not the
    // connection's task has run yet.
    tokio::time::pause();
    tokio::time::advance(Duration::from_millis(10_001)).await;
    until(|| listener.pending.total() == 0).await;
    tokio::time::resume();
    drop(stalled);
    let _stalled = stall(&listener, flooder, 2).await;
    assert_refused(aliased(&listener, flooder).await).await;

    // An established connection gives its slot back while it stays up:
    // three peers from one source come in one after another under a cap of
    // two.
    let mut peers = Vec::new();
    for vmac in [[0x21; 6], [0x22; 6], [0x23; 6]] {
        let (peer, reply) = connect(&listener, &ca, vmac).await;
        assert_eq!(reply.function, ScFunction::ConnectAccept);
        peers.push(peer);
    }
    assert_eq!(listener.pending.total(), 2);
}

#[tokio::test]
async fn the_listener_wide_cap_still_holds_across_sources() {
    let ca = TestCa::generate();
    let listener = start(&ca, |config| {
        config
            .with_max_established_peers(4)
            .with_max_handshakes_per_source(2)
    })
    .await;
    let _a = stall(&listener, ip("192.0.2.1"), 2).await;
    let _b = stall(&listener, ip("192.0.2.2"), 2).await;
    // A third source with nothing pending meets the listener-wide cap.
    assert_refused(aliased(&listener, ip("192.0.2.3")).await).await;
    assert_eq!(listener.pending.total(), 4);
}

#[tokio::test]
async fn zero_per_source_is_refused_before_bind() {
    let ca = TestCa::generate();
    let occupied = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = DirectAcceptConfig::new(
        occupied.local_addr().unwrap(),
        [0xAA; 6],
        [9; 16],
        ca.node_config(vec!["localhost".into()]),
    )
    .with_max_handshakes_per_source(0);
    let error = DirectListener::start(config).await.err().unwrap();
    assert!(error.to_string().contains("per source"), "{error}");
}
