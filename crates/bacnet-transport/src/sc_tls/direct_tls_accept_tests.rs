//! The direct listener's TLS accept under its deadline (#2887). Under
//! `prefer-hybrid` the listener reads the ClientHello before it chooses a
//! configuration; the connect deadline and the accept slot cover that read.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::port_ownership::connect_loopback;
use crate::sc::ScKeyExchangePolicy;
use crate::sc_tls::direct_accept::direct_accept_tests::TestCa;
use crate::sc_tls::{DirectAcceptConfig, DirectListener};

// Keep a paused clock from jumping ahead while real loopback I/O waits for
// the reactor. The wall-clock bound catches a broken barrier.
async fn poll_io<F: std::future::Future>(future: F) -> F::Output {
    tokio::pin!(future);
    let started = std::time::Instant::now();
    loop {
        if let std::task::Poll::Ready(value) = futures_util::poll!(&mut future) {
            return value;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "loopback I/O stalled"
        );
        tokio::task::yield_now().await;
    }
}

async fn until(predicate: impl Fn() -> bool) {
    poll_io(async {
        while !predicate() {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

/// Lets the tasks the last clock advance woke run before a check that a
/// deadline has not fired yet.
async fn settle() {
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_silent_or_partial_client_hello_is_cut_at_the_connect_deadline() {
    let budget = Duration::from_secs(2);
    let ca = TestCa::generate();
    let tls = ca.node_config(vec!["localhost".into()]);
    assert_eq!(tls.key_exchange_policy(), ScKeyExchangePolicy::PreferHybrid);
    let config = DirectAcceptConfig::new("127.0.0.1:0".parse().unwrap(), [0xAA; 6], [9; 16], tls)
        .with_connect_timeout(budget);
    let (mut listener, _rx) = poll_io(DirectListener::start(config)).await.unwrap();
    let address = listener.local_addr();
    let mut silent = poll_io(connect_loopback(address)).await;
    let mut partial = poll_io(connect_loopback(address)).await;
    // A handshake record header and the start of a ClientHello.
    poll_io(partial.write_all(&[0x16, 0x03, 0x01, 0x00, 0x10, 0x01]))
        .await
        .unwrap();
    until(|| listener.active_connections() == 2).await;

    tokio::time::advance(budget - Duration::from_millis(1)).await;
    settle().await;
    assert_eq!(listener.active_connections(), 2, "the deadline fired early");
    tokio::time::advance(Duration::from_millis(2)).await;
    let (mut a, mut b) = ([0; 1], [0; 1]);
    let (a, b) = poll_io(async { tokio::join!(silent.read(&mut a), partial.read(&mut b)) }).await;
    assert!(matches!(a, Ok(0) | Err(_)), "silent client kept: {a:?}");
    assert!(matches!(b, Ok(0) | Err(_)), "partial client kept: {b:?}");
    until(|| listener.active_connections() == 0).await;
    assert!(listener.sessions().is_empty());
    poll_io(listener.stop()).await;
}
