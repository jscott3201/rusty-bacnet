//! The hub counts each WebSocket upgrade it refuses (#2888): one case per
//! reason, each named in its log line, and nothing else. A successful
//! upgrade, a failed TLS handshake and a peer that ends before its request
//! is complete leave the count alone; so do expired TLS and upgrade budgets,
//! which `deadline_tests` and `deadline_capacity_tests` check against the
//! whole outcome snapshot.

use super::deadline_test_support::{TestTls, until};
use super::*;
use crate::log_capture::LogCapture;
use crate::port_ownership::connect_loopback;
use crate::sc_frame::{BACNET_SC_DIRECT_SUBPROTOCOL, BACNET_SC_HUB_SUBPROTOCOL};
use crate::sc_tls::upgrade_key_test_support::{
    MALFORMED_KEYS, VALID_KEY, switched, upgrade_answer,
};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::error::{CapacityError, ProtocolError};
use tokio_tungstenite::tungstenite::http::{Response, StatusCode};

const FAILED: &str = "Hub WebSocket upgrade failed";

/// A valid hub upgrade request after `change` has edited its lines.
fn request(change: impl FnOnce(&mut Vec<String>)) -> Vec<u8> {
    let mut lines = vec![
        "GET / HTTP/1.1".to_owned(),
        "Host: localhost".to_owned(),
        "Upgrade: websocket".to_owned(),
        "Connection: Upgrade".to_owned(),
        "Sec-WebSocket-Version: 13".to_owned(),
        format!("Sec-WebSocket-Key: {VALID_KEY}"),
        format!("Sec-WebSocket-Protocol: {BACNET_SC_HUB_SUBPROTOCOL}"),
    ];
    change(&mut lines);
    let mut text = lines.join("\r\n");
    text.push_str("\r\n\r\n");
    text.into_bytes()
}

fn without(name: &'static str) -> impl FnOnce(&mut Vec<String>) {
    move |lines| lines.retain(|line| !line.starts_with(&format!("{name}:")))
}

fn replaced(start: &'static str, with: String) -> impl FnOnce(&mut Vec<String>) {
    move |lines| {
        for line in lines.iter_mut().filter(|line| line.starts_with(start)) {
            line.clone_from(&with);
        }
    }
}

/// Write `bytes` to the hub and read what it sends until it ends the
/// connection. The hub may end it before a long request is all written.
async fn until_closed<S>(stream: S, bytes: Vec<u8>) -> Vec<u8>
where
    S: AsyncRead + AsyncWrite,
{
    let (mut read, mut write) = tokio::io::split(stream);
    let send = async move {
        let _ = write.write_all(&bytes).await;
        write
    };
    let answer = async {
        let mut answer = Vec::new();
        let mut buf = [0u8; 1024];
        // An error is the hub closing without TLS close_notify.
        while let Ok(n @ 1..) = read.read(&mut buf).await {
            answer.extend_from_slice(&buf[..n]);
        }
        answer
    };
    let (_write, answer) =
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(send, answer) })
            .await
            .expect("the hub neither answered nor closed");
    answer
}

async fn refused(hub: &ScHub) -> u64 {
    hub.status().await.outcomes.websocket_upgrade_refusals
}

#[tokio::test]
async fn hub_counts_each_refused_upgrade_once_and_names_its_reason() {
    let (logs, _guard) = LogCapture::start();
    let tls = TestTls::new();
    let mut hub = ScHub::start("127.0.0.1:0", tls.hub_config.clone(), [0x10; 6], [0x10; 16])
        .await
        .unwrap();
    let protocol = |error| WsError::Protocol(error).to_string();
    let bad_request = WsError::Http(Box::new(
        Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .body(None)
            .unwrap(),
    ))
    .to_string();
    let mut junk = request(|_| {});
    junk.extend_from_slice(b"junk");
    let cases = [
        (
            "no subprotocol",
            request(without("Sec-WebSocket-Protocol")),
            bad_request.clone(),
        ),
        (
            "the direct subprotocol",
            request(replaced(
                "Sec-WebSocket-Protocol",
                format!("Sec-WebSocket-Protocol: {BACNET_SC_DIRECT_SUBPROTOCOL}"),
            )),
            bad_request,
        ),
        (
            "POST",
            request(replaced("GET", "POST / HTTP/1.1".to_owned())),
            protocol(ProtocolError::WrongHttpMethod),
        ),
        (
            "HTTP/1.0",
            request(replaced("GET", "GET / HTTP/1.0".to_owned())),
            protocol(ProtocolError::WrongHttpVersion),
        ),
        (
            "no Connection",
            request(without("Connection")),
            protocol(ProtocolError::MissingConnectionUpgradeHeader),
        ),
        (
            "no Upgrade",
            request(without("Upgrade")),
            protocol(ProtocolError::MissingUpgradeWebSocketHeader),
        ),
        (
            "version 8",
            request(replaced(
                "Sec-WebSocket-Version",
                "Sec-WebSocket-Version: 8".to_owned(),
            )),
            protocol(ProtocolError::MissingSecWebSocketVersionHeader),
        ),
        (
            "no key",
            request(without("Sec-WebSocket-Key")),
            protocol(ProtocolError::MissingSecWebSocketKey),
        ),
        (
            "a malformed key",
            request(replaced(
                "Sec-WebSocket-Key",
                format!("Sec-WebSocket-Key: {}", MALFORMED_KEYS[0]),
            )),
            protocol(ProtocolError::InvalidSecWebSocketKey),
        ),
        (
            "bytes after the request",
            junk,
            protocol(ProtocolError::JunkAfterRequest),
        ),
        (
            "a header line with no name",
            request(|lines| lines.push("no colon here".to_owned())),
            "httparse error".to_owned(),
        ),
        (
            "too many headers",
            request(|lines| lines.extend((0..130).map(|n| format!("X-Filler-{n}: 1")))),
            WsError::Capacity(CapacityError::TooManyHeaders).to_string(),
        ),
        (
            "a request over 64 KiB",
            request(|lines| lines.push(format!("X-Filler: {}", "a".repeat(70_000)))),
            WsError::AttackAttempt.to_string(),
        ),
    ];
    for (count, (case, bytes, reason)) in cases.into_iter().enumerate() {
        let tcp = connect_loopback(hub.local_addr().unwrap()).await;
        let answer = until_closed(tls.connect_tls(tcp).await, bytes).await;
        assert!(!switched(&answer), "{case} upgraded");
        if reason.starts_with("HTTP error") {
            assert!(answer.starts_with(b"HTTP/1.1 400"), "{case}");
        }
        until!(|| hub.active.load(Ordering::Acquire) == 0).await;
        assert_eq!(refused(&hub).await, count as u64 + 1, "{case}");
        let events = logs.matching(FAILED);
        assert_eq!(events.len(), count + 1, "{case}: {events:?}");
        let message = &events[count].fields["message"];
        assert!(message.contains(&reason), "{case}: {message}");
    }
    hub.stop().await;
}

#[tokio::test]
async fn hub_counts_no_refusal_for_an_upgrade_a_tls_failure_or_a_peer_that_ends() {
    let (logs, _guard) = LogCapture::start();
    let tls = TestTls::new();
    let mut hub = ScHub::start("127.0.0.1:0", tls.hub_config.clone(), [0x10; 6], [0x10; 16])
        .await
        .unwrap();
    let address = hub.local_addr().unwrap();

    let mut upgraded = tls.connect_tls(connect_loopback(address).await).await;
    let answer = upgrade_answer(&mut upgraded, "/", BACNET_SC_HUB_SUBPROTOCOL, VALID_KEY).await;
    assert!(switched(&answer), "{}", String::from_utf8_lossy(&answer));
    drop(upgraded);
    until!(|| hub.active.load(Ordering::Acquire) == 0).await;

    // Not TLS at all: the TLS handshake fails, before any upgrade.
    until_closed(
        connect_loopback(address).await,
        b"not a TLS record".to_vec(),
    )
    .await;
    until!(|| hub.active.load(Ordering::Acquire) == 0).await;

    // Half a request, then the peer ends the connection cleanly.
    let mut partial = tls.connect_tls(connect_loopback(address).await).await;
    partial
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n")
        .await
        .unwrap();
    partial.shutdown().await.unwrap();
    until!(|| hub.active.load(Ordering::Acquire) == 0).await;
    let ended = logs.matching(FAILED);
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert!(
        ended[0].fields["message"]
            .ends_with(&WsError::Protocol(ProtocolError::HandshakeIncomplete).to_string()),
        "{ended:?}"
    );

    assert_eq!(hub.status().await.outcomes, ScHubOutcomeCounts::default());
    hub.stop().await;
}
