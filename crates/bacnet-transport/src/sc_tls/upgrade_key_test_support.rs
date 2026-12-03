//! What the hub's and the direct listener's malformed-key tests share
//! (#2871): tungstenite 0.30 refuses an upgrade request whose
//! `Sec-WebSocket-Key` is not 16 octets in base64 (RFC 6455, 4.1), where
//! 0.29 answered any key.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Error as TungsteniteError;
use tokio_tungstenite::tungstenite::error::ProtocolError;

/// The sample key of RFC 6455, 1.3: 16 octets in base64.
pub(crate) const VALID_KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";

/// Keys a non-conforming client might send: the sample key without its
/// padding (22 characters), 24 characters that are not base64, and 24
/// base64 characters that decode to 18 octets.
pub(crate) const MALFORMED_KEYS: [&str; 3] = [
    "dGhlIHNhbXBsZSBub25jZQ",
    "dGhlIHNhbXBsZSBub25jZQ!!",
    "AAAAAAAAAAAAAAAAAAAAAAAA",
];

/// How tungstenite's refusal of such a key reads, as the listeners log it.
pub(crate) fn refusal() -> String {
    TungsteniteError::Protocol(ProtocolError::InvalidSecWebSocketKey).to_string()
}

/// Send an upgrade request for `path` with `subprotocol` and `key` over
/// `stream`, and return what came back: the answer's status line and
/// headers, or what arrived before the listener ended the connection.
pub(crate) async fn upgrade_answer<S>(
    stream: &mut S,
    path: &str,
    subprotocol: &str,
    key: &str,
) -> Vec<u8>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Protocol: {subprotocol}\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut buf = [0u8; 512];
        while !answer.windows(4).any(|end| end == b"\r\n\r\n") {
            // An error here is the listener closing without TLS
            // close_notify: the connection ended either way.
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => answer.extend_from_slice(&buf[..n]),
            }
        }
    })
    .await
    .expect("the listener neither answered nor closed");
    answer
}

/// Whether `answer` accepts the upgrade.
pub(crate) fn switched(answer: &[u8]) -> bool {
    answer.starts_with(b"HTTP/1.1 101")
}
