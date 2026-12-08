//! A hub's NAK reason is its own text, any UTF-8 up to the frame's size:
//! the connect error keeps it escaped and cut (#2909), so no screen, log,
//! Python exception or MCP error that shows the error gets a control
//! character, a bidi override, a line of the hub's own or the whole text.

use bacnet_types::enums::{ErrorClass, ErrorCode};
use bytes::Bytes;

use super::*;
use crate::port::TransportPort;
use crate::sc::{LoopbackWebSocket, ScTransport};
use crate::sc_frame::ScMessage;

/// A Connect-Request NAK answering `message_id`, with `details`.
fn nak(message_id: u16, details: &str) -> ScMessage {
    let mut payload = vec![ScFunction::ConnectRequest.to_raw(), 0x01, 0x00];
    payload.extend_from_slice(&ErrorClass::COMMUNICATION.to_raw().to_be_bytes());
    payload.extend_from_slice(&ErrorCode::NODE_DUPLICATE_VMAC.to_raw().to_be_bytes());
    payload.extend_from_slice(details.as_bytes());
    ScMessage {
        function: ScFunction::Result,
        message_id,
        originating_vmac: None,
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::from(payload),
    }
}

#[tokio::test]
async fn a_hostile_nak_reason_is_escaped_and_cut() {
    let (ws_client, ws_server) = LoopbackWebSocket::pair();
    let mut transport = ScTransport::new(ws_client, [0x01; 6])
        .with_device_uuid([1; 16])
        .with_connect_timeout_ms(5000);
    // A screen clear, a right-to-left override, a line that passes for
    // the error's own, and the rest of the largest NAK the connect path
    // takes: it drops a frame over the local Max-BVLC-Length, 5705 octets
    // unless set higher (up to 64 KiB, cut the same way).
    let prefix = "\u{1b}[2J\u{202e}evil\nfake: line";
    let header = 4 + 7;
    let room = usize::from(crate::sc_limits::DEFAULT_MAX_BVLC_LENGTH) - header;
    let details = format!("{prefix}{}", "x".repeat(room - prefix.len()));
    let sent = details.chars().count();
    let hub = tokio::spawn(async move {
        let data = ws_server.recv().await.unwrap();
        let request = decode_sc_message(&data).unwrap();
        assert_eq!(request.function, ScFunction::ConnectRequest);
        let mut buf = BytesMut::new();
        encode_sc_message(&mut buf, &nak(request.message_id, &details));
        ws_server.send(buf.freeze()).await.unwrap();
    });

    let error = transport.start().await.unwrap_err();
    let Some(ScConnectError::HandshakeNak { error_details, .. }) =
        ScConnectError::from_error(&error)
    else {
        panic!("expected a NAK, got {error:?}");
    };
    // The escaped prefix is 33 characters, so 223 of the x fit in 256.
    let escaped_prefix = r"\u{1b}[2J\u{202e}evil\nfake: line";
    let kept = 20 + 223;
    assert_eq!(
        *error_details,
        format!(
            "{escaped_prefix}{}… ({} more characters)",
            "x".repeat(223),
            sent - kept
        )
    );
    let shown = error.to_string();
    assert!(shown.contains(escaped_prefix), "{shown}");
    assert!(shown.len() < 1024, "{}", shown.len());
    assert!(
        shown.chars().all(|ch| ch == '…' || matches!(ch, ' '..='~')),
        "{shown}"
    );
    hub.await.unwrap();
}
