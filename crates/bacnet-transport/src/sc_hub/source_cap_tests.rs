//! The hub's cap on pending handshakes per source address (#2914), which
//! applies from half of its handshake slots, over real TLS on loopback.
//! A test can't bind a second loopback address on
//! every platform (macOS has only 127.0.0.1 until an alias is added), so a
//! flooding source's sockets are bound first and their ports aliased to a
//! documentation address in the hub's table; other peers stay 127.0.0.1.
use super::deadline_capacity_tests::CountedHub;
use super::deadline_test_support::*;
use super::*;
use crate::sc_tls::boxed;
use std::net::IpAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};

const FLOODER: &str = "192.0.2.66";

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

/// A TCP connection to the hub that the hub counts as one from `source`.
async fn aliased(hub: &CountedHub, source: IpAddr) -> TcpStream {
    let socket = TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let port = socket.local_addr().unwrap().port();
    hub.admission.pending.alias(port, source);
    socket.connect(hub.address).await.unwrap()
}

/// Open `count` connections from `source` that never send a ClientHello,
/// each seen admitted before the next.
async fn stall(hub: &CountedHub, source: IpAddr, count: usize) -> Vec<TcpStream> {
    let mut stalled = Vec::new();
    for _ in 0..count {
        let admitted = hub.active.load(Ordering::Acquire) + 1;
        stalled.push(aliased(hub, source).await);
        until!(|| hub.active.load(Ordering::Acquire) == admitted).await;
    }
    stalled
}

/// The hub drops the connection at accept: the peer reads its end.
async fn assert_refused(mut tcp: TcpStream) {
    assert!(matches!(
        poll_io(tcp.read(&mut [0; 1])).await,
        Ok(0) | Err(_)
    ));
}

/// `source` holds its whole share: its next connection is refused, and the
/// refusals so far number `drops`.
async fn at_cap(hub: &CountedHub, source: IpAddr, drops: u64) {
    assert_refused(aliased(hub, source).await).await;
    assert_eq!(
        hub.hub
            .status()
            .await
            .outcomes
            .source_handshake_accept_drops,
        drops
    );
}

/// A peer from `source` (or loopback) that completes TLS, the upgrade and
/// registration as `vmac`.
async fn register(tls: &TestTls, hub: &CountedHub, source: Option<IpAddr>, vmac: Vmac) -> ClientWs {
    let mut ws = match source {
        None => tls.websocket(hub.address).await,
        Some(source) => {
            let tcp = aliased(hub, source).await;
            let stream = boxed(|| tls.connect_tls(tcp)).await;
            let request = tokio_tungstenite::tungstenite::client::ClientRequestBuilder::new(
                format!("wss://localhost:{}", hub.address.port())
                    .parse()
                    .unwrap(),
            )
            .with_sub_protocol(crate::sc_frame::BACNET_SC_HUB_SUBPROTOCOL);
            boxed(|| tokio_tungstenite::client_async(request, stream))
                .await
                .unwrap()
                .0
        }
    };
    ws.send(request(vmac, [vmac[0]; 16])).await.unwrap();
    assert!(
        matches!(poll_io(ws.next()).await, Some(Ok(Message::Binary(data))) if data[0] == 7),
        "expected Connect-Accept"
    );
    ws
}

fn limits(max_handshakes: usize, per_source: usize) -> ScHubAdmissionLimits {
    ScHubAdmissionLimits::new(DEFAULT_MAX_CLIENTS, max_handshakes, per_source).unwrap()
}

#[tokio::test]
async fn a_quiet_hub_admits_a_burst_from_one_source() {
    let tls = TestTls::new();
    let mut hub = CountedHub::start_with_limits(
        &tls,
        ScHubHandshakeTimeouts::default(),
        ScHubAdmissionLimits::default(),
    )
    .await;
    // Half of the default 256 handshake slots is far off, so the source's
    // share of 8 does not apply yet.
    let burst = DEFAULT_MAX_HANDSHAKES_PER_SOURCE + 4;
    let _stalled = stall(&hub, ip(FLOODER), burst).await;
    let status = hub.hub.status().await;
    assert_eq!(status.handshake_count, burst);
    assert_eq!(status.outcomes, ScHubOutcomeCounts::default());
    stopped(&mut hub).await;
    assert_eq!(
        hub.admission.pending.total(),
        0,
        "stop gives every slot back"
    );
}

#[tokio::test]
async fn a_busy_hub_refuses_a_source_over_its_share_and_serves_another() {
    let tls = TestTls::new();
    // Two per source once 4 of the 8 handshake slots are held.
    let hub =
        CountedHub::start_with_limits(&tls, ScHubHandshakeTimeouts::default(), limits(8, 2)).await;
    // Under the threshold, one source fills half the slots.
    let _flood = stall(&hub, ip(FLOODER), 4).await;
    // From it, the source's next connection is dropped at accept, whatever
    // its port.
    at_cap(&hub, ip(FLOODER), 1).await;
    // A second source gets its share of two, and no more.
    let second = ip("192.0.2.67");
    let _second = stall(&hub, second, 2).await;
    at_cap(&hub, second, 2).await;
    let status = hub.hub.status().await;
    assert_eq!(status.handshake_count, 6);
    assert_eq!(
        status.outcomes,
        ScHubOutcomeCounts {
            source_handshake_accept_drops: 2,
            ..ScHubOutcomeCounts::default()
        }
    );
    // Another source still completes TLS, the upgrade and registration.
    let _registered = register(&tls, &hub, None, [0x42; 6]).await;
    let status = hub.hub.status().await;
    assert_eq!((status.client_count, status.handshake_count), (1, 6));
}

#[tokio::test]
async fn the_cap_frees_its_slots_however_handshakes_end() {
    let tls = TestTls::new();
    let timeouts = ScHubHandshakeTimeouts::new(
        Duration::from_secs(10),
        Duration::from_secs(10),
        Duration::from_secs(5),
    )
    .unwrap();
    // Two per source once 2 of the 4 handshake slots are held: one source
    // at its share is also at the threshold.
    let hub = CountedHub::start_with_limits(&tls, timeouts, limits(4, 2)).await;
    let flooder = ip(FLOODER);

    // A failed TLS handshake gives its slot back.
    let stalled = stall(&hub, flooder, 2).await;
    at_cap(&hub, flooder, 1).await;
    for mut tcp in stalled {
        tcp.write_all(b"not a TLS record").await.unwrap();
    }
    until!(|| hub.active.load(Ordering::Acquire) == 0).await;

    // So does an expired one.
    let stalled = stall(&hub, flooder, 2).await;
    at_cap(&hub, flooder, 2).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_millis(10_001)).await;
    until!(|| hub.active.load(Ordering::Acquire) == 0).await;
    tokio::time::resume();
    drop(stalled);
    assert_eq!(hub.hub.status().await.outcomes.tls_timeouts, 2);

    // A registration gives its slot back while the connection stays up.
    let _first = register(&tls, &hub, Some(flooder), [0x42; 6]).await;
    let _second = register(&tls, &hub, Some(flooder), [0x43; 6]).await;
    let stalled = stall(&hub, flooder, 2).await;
    at_cap(&hub, flooder, 3).await;
    drop(stalled);
    until!(|| hub.admission.pending.total() == 0).await;

    // So does a refusal after TLS: a Connect-Request claiming the hub's
    // own VMAC is refused and closed.
    let mut refused = register_refused(&tls, &hub, flooder).await;
    assert!(matches!(
        poll_io(refused.next()).await,
        Some(Ok(Message::Close(_)) | Err(_)) | None
    ));
    until!(|| hub.admission.pending.total() == 0).await;
    let _stalled = stall(&hub, flooder, 2).await;
    at_cap(&hub, flooder, 4).await;
    let status = hub.hub.status().await;
    assert_eq!((status.client_count, status.handshake_count), (2, 2));
    assert_eq!(status.outcomes.handshake_accept_drops, 0);
}

/// A peer from `source` whose Connect-Request is refused (it claims the
/// hub's VMAC), after the NAK.
async fn register_refused(tls: &TestTls, hub: &CountedHub, source: IpAddr) -> ClientWs {
    let tcp = aliased(hub, source).await;
    let stream = boxed(|| tls.connect_tls(tcp)).await;
    let request = tokio_tungstenite::tungstenite::client::ClientRequestBuilder::new(
        format!("wss://localhost:{}", hub.address.port())
            .parse()
            .unwrap(),
    )
    .with_sub_protocol(crate::sc_frame::BACNET_SC_HUB_SUBPROTOCOL);
    let mut ws = boxed(|| tokio_tungstenite::client_async(request, stream))
        .await
        .unwrap()
        .0;
    ws.send(request_for(hub.hub.hub_vmac())).await.unwrap();
    assert!(
        matches!(poll_io(ws.next()).await, Some(Ok(Message::Binary(data))) if data[0] == 0),
        "expected a BVLC-Result NAK"
    );
    ws
}

fn request_for(vmac: Vmac) -> Message {
    request(vmac, [0x77; 16])
}

#[tokio::test]
async fn the_hub_wide_cap_still_holds_across_sources() {
    let tls = TestTls::new();
    let hub =
        CountedHub::start_with_limits(&tls, ScHubHandshakeTimeouts::default(), limits(4, 2)).await;
    let _a = stall(&hub, ip("192.0.2.1"), 2).await;
    let _b = stall(&hub, ip("192.0.2.2"), 2).await;
    // A third source with nothing pending meets the hub-wide cap.
    assert_refused(aliased(&hub, ip("192.0.2.3")).await).await;
    assert_refused(crate::port_ownership::connect_loopback(hub.address).await).await;
    let status = hub.hub.status().await;
    assert_eq!(status.handshake_count, 4);
    assert_eq!(
        status.outcomes,
        ScHubOutcomeCounts {
            handshake_accept_drops: 2,
            ..ScHubOutcomeCounts::default()
        }
    );
}

async fn stopped(hub: &mut CountedHub) {
    hub.hub.stop().await;
}
