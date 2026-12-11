//! Connect-Request / Connect-Accept handshake for BACnet/SC transports.

use std::sync::Arc;
use std::time::Duration;

use bacnet_types::error::Error;
use bytes::BytesMut;
use tokio::sync::{Mutex, watch};
use tracing::{debug, warn};

use crate::sc_frame::{
    ScBvlcResult, ScFunction, decode_sc_bvlc_result, decode_sc_message, encode_sc_message,
};

use super::{
    ScConnectError, ScConnection, ScConnectionState, WebSocketPort,
    diagnostic_throttle::DiagnosticThrottle, heartbeat,
};

fn notify_state(state_tx: Option<&watch::Sender<ScConnectionState>>, state: ScConnectionState) {
    if let Some(state_tx) = state_tx {
        state_tx.send_replace(state);
    }
}

/// The most characters of a NAK's details the connect error keeps, escapes
/// counted, as of a WebSocket close reason.
pub(crate) const NAK_DETAILS_CHARS: usize = 256;

fn malformed_bvlc_result_error(error: Error) -> Error {
    match error {
        Error::Decoding(refused) => ScConnectError::MalformedBvlcResult {
            offset: refused.offset,
            message: refused.message().to_string(),
        }
        .into_bacnet_error(),
        other => other,
    }
}

#[cfg(test)]
#[path = "connect_validation_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "nak_details_tests.rs"]
mod nak_details_tests;

/// Close a socket the transport gives up after [`perform_handshake`]
/// failed, as the initiator does on leaving AWAITING_ACCEPT (Annex
/// AB.6.2.2, #2520), within the close grace. See [`failed_connect_close`].
pub(super) async fn close_failed_connect<W: WebSocketPort>(ws: &W, error: &Error) {
    if let Some(status) = failed_connect_close(error) {
        super::close_within_grace(ws, status).await;
    }
}

/// The close for a failed Connect exchange: 1000 after the hub refused it
/// with a NAK, an orderly end; no status when the reply never came, did not
/// decode or made no sense, the peer's fault as the hub reads one. `None`
/// when sending or receiving failed: the socket is gone already.
fn failed_connect_close(error: &Error) -> Option<Option<u16>> {
    if matches!(error, Error::Timeout(_) | Error::Decoding(_)) {
        return Some(None);
    }
    match ScConnectError::from_error(error)? {
        ScConnectError::HandshakeNak { .. } => Some(Some(super::CLOSE_NORMAL)),
        ScConnectError::MalformedBvlcResult { .. }
        | ScConnectError::UnexpectedResultAck { .. }
        | ScConnectError::ConnectAcceptMismatch => Some(None),
        _ => None,
    }
}

/// Perform the Connect-Request / Connect-Accept handshake on a WebSocket.
///
/// Used for both the initial connection and reconnection attempts.
pub(super) async fn perform_handshake<W: WebSocketPort>(
    ws: &W,
    conn: &Arc<Mutex<ScConnection>>,
    state_tx: Option<&watch::Sender<ScConnectionState>>,
    timeout_ms: u64,
) -> Result<(), Error> {
    {
        let mut c = conn.lock().await;
        let msg = c.build_connect_request();
        notify_state(state_tx, c.state);
        let mut buf = BytesMut::new();
        encode_sc_message(&mut buf, &msg);
        if let Err(e) = ws.send(buf.freeze()).await {
            c.abort_connect();
            notify_state(state_tx, c.state);
            return Err(e);
        }
    }

    let timeout_dur = Duration::from_millis(timeout_ms);
    // Owner-local bound for handshake oversize diagnostics only. Fresh per
    // handshake so one peer's flood cannot suppress another handshake's
    // first diagnostic. Wire decisions (drop-and-wait) are unchanged.
    let mut malformed_diag = DiagnosticThrottle::new();
    let accept_result = tokio::time::timeout(timeout_dur, async {
        loop {
            let data = match ws.recv().await {
                Ok(data) => data,
                Err(e) => {
                    let mut c = conn.lock().await;
                    c.abort_connect();
                    notify_state(state_tx, c.state);
                    return Err(e);
                }
            };
            if data.len() > conn.lock().await.max_bvlc_length as usize {
                if malformed_diag.should_emit_now() {
                    let suppressed = malformed_diag.take_suppressed();
                    if suppressed > 0 {
                        warn!("BACnet/SC connect frame exceeds local Max-BVLC-Length, dropping (suppressed {suppressed} similar diagnostics)");
                    } else {
                        warn!("BACnet/SC connect frame exceeds local Max-BVLC-Length, dropping");
                    }
                }
                continue;
            }
            let msg = match decode_sc_message(&data) {
                Ok(msg) => msg,
                Err(e) if heartbeat::is_bvlc_result_wire(&data) => {
                    let mut c = conn.lock().await;
                    c.abort_connect();
                    notify_state(state_tx, c.state);
                    return Err(malformed_bvlc_result_error(e));
                }
                Err(e) => {
                    let mut c = conn.lock().await;
                    c.abort_connect();
                    notify_state(state_tx, c.state);
                    return Err(e);
                }
            };
            if msg.function == ScFunction::ConnectAccept {
                if crate::sc_frame::connect_message_error(&msg).is_some() {
                    continue;
                }
                return Ok::<_, Error>(msg);
            }
            if msg.function == ScFunction::Result {
                let result = decode_sc_bvlc_result(&msg);
                let mut c = conn.lock().await;
                return match result {
                    Ok(result) => match &result {
                        ScBvlcResult::Nak {
                            result_for,
                            error_class,
                            error_code,
                            error_header_marker,
                            error_details,
                        } => {
                            let duplicate_vmac =
                                c.handle_connect_result(msg.message_id, &result)?;
                            notify_state(state_tx, c.state);
                            Err(ScConnectError::HandshakeNak {
                                result_for: *result_for,
                                error_header_marker: *error_header_marker,
                                error_class: *error_class,
                                error_code: *error_code,
                                // The hub's own text, up to about 64 KiB of
                                // any UTF-8: escaped and cut before any
                                // message holds it (#2909).
                                error_details: crate::peer_text::bounded(
                                    error_details,
                                    NAK_DETAILS_CHARS,
                                ),
                                duplicate_vmac_reseeded: duplicate_vmac,
                            }
                            .into_bacnet_error())
                        }
                        ScBvlcResult::Ack { result_for } => {
                            let _ = c.handle_connect_result(msg.message_id, &result);
                            notify_state(state_tx, c.state);
                            Err(ScConnectError::UnexpectedResultAck {
                                result_for: *result_for,
                            }
                            .into_bacnet_error())
                        }
                    },
                    Err(e) => {
                        c.abort_connect();
                        notify_state(state_tx, c.state);
                        Err(malformed_bvlc_result_error(e))
                    }
                };
            }
        }
    })
    .await;

    match accept_result {
        Ok(Ok(msg)) => {
            let mut c = conn.lock().await;
            if c.handle_connect_accept(&msg) {
                notify_state(state_tx, c.state);
                debug!("BACnet/SC connected");
                Ok(())
            } else {
                c.abort_connect();
                notify_state(state_tx, c.state);
                Err(ScConnectError::ConnectAcceptMismatch.into_bacnet_error())
            }
        }
        Ok(Err(e)) => {
            let mut c = conn.lock().await;
            c.abort_connect();
            notify_state(state_tx, c.state);
            Err(e)
        }
        Err(_) => {
            let mut c = conn.lock().await;
            c.abort_connect();
            notify_state(state_tx, c.state);
            Err(Error::Timeout(timeout_dur))
        }
    }
}
