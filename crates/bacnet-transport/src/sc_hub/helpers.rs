//! Shared helpers for BACnet/SC hub connection handling.

use std::collections::HashMap;
use std::sync::Arc;

use crate::sc_frame::encode_sc_message;
use bacnet_types::enums::{ErrorClass, ErrorCode};
use bytes::{Bytes, BytesMut};
use futures_util::SinkExt;
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message;

use crate::sc_frame::{BACNET_SC_HUB_SUBPROTOCOL, ScFunction, ScMessage, Vmac};

use super::{
    Clients, ConnectRequestVmacDisposition, DeviceUuid, HubClient, HubClientRegistrationDecision,
    RelayLimitDecision, WsSink,
};

/// Build the hub's Connect-Accept advertising its VMAC, UUID and size limits.
pub(super) fn connect_accept_message(
    message_id: u16,
    hub_vmac: Vmac,
    hub_uuid: DeviceUuid,
) -> ScMessage {
    let mut payload = Vec::with_capacity(26);
    payload.extend_from_slice(&hub_vmac);
    payload.extend_from_slice(&hub_uuid);
    payload.extend_from_slice(&super::HUB_MAX_BVLC_LENGTH.to_be_bytes());
    payload.extend_from_slice(&super::HUB_MAX_NPDU_LENGTH.to_be_bytes());
    ScMessage {
        function: ScFunction::ConnectAccept,
        message_id,
        originating_vmac: None,
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::from(payload),
    }
}

pub(super) fn offers_websocket_subprotocol(
    request: &tokio_tungstenite::tungstenite::handshake::server::Request,
    expected: &str,
) -> bool {
    request
        .headers()
        .get("Sec-WebSocket-Protocol")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(',').any(|p| p.trim() == expected))
        .unwrap_or(false)
}

pub(super) fn websocket_subprotocol_error_response()
-> tokio_tungstenite::tungstenite::handshake::server::ErrorResponse {
    tokio_tungstenite::tungstenite::http::Response::builder()
        .status(tokio_tungstenite::tungstenite::http::StatusCode::BAD_REQUEST)
        .body(Some(format!(
            "BACnet/SC hub requires WebSocket subprotocol {BACNET_SC_HUB_SUBPROTOCOL}"
        )))
        .expect("static WebSocket error response is valid")
}

/// Whether a failed WebSocket upgrade is the hub refusing the request it
/// read (#2888), as opposed to the peer or the link giving out. tungstenite
/// reports the subprotocol check's refusal above as the 400 answer it sent;
/// a request it would not take as an upgrade (method, HTTP version, an
/// absent or malformed `Connection`, `Upgrade`, `Sec-WebSocket-Version` or
/// `Sec-WebSocket-Key`, bytes after the request) as a protocol error; and
/// one it cannot parse, or that holds more headers or bytes than it reads,
/// as a format, capacity or attack error. A connection that ends before the
/// request is complete, and an I/O failure, are not refusals.
pub(super) fn upgrade_refused(error: &tokio_tungstenite::tungstenite::Error) -> bool {
    use tokio_tungstenite::tungstenite::{Error, error::ProtocolError};
    match error {
        Error::Protocol(ProtocolError::HandshakeIncomplete) => false,
        Error::Http(_)
        | Error::Protocol(_)
        | Error::HttpFormat(_)
        | Error::Capacity(_)
        | Error::AttackAttempt => true,
        _ => false,
    }
}

pub(super) fn unexpected_bvlc_function_error_code(function: ScFunction) -> ErrorCode {
    match function {
        ScFunction::Unknown(_) => ErrorCode::BVLC_FUNCTION_UNKNOWN,
        _ => ErrorCode::UNEXPECTED_DATA,
    }
}

pub(super) fn connect_request_vmac_disposition(
    vmac: Vmac,
    hub_vmac: Vmac,
) -> ConnectRequestVmacDisposition {
    // A reserved VMAC never gets here: the Connect-Request check NAKs it.
    if vmac == hub_vmac {
        ConnectRequestVmacDisposition::Nak(
            ErrorClass::COMMUNICATION,
            ErrorCode::NODE_DUPLICATE_VMAC,
        )
    } else {
        ConnectRequestVmacDisposition::Accept
    }
}

pub(super) fn hub_client_registration_decision<I>(
    requested_vmac: Vmac,
    device_uuid: DeviceUuid,
    existing_clients: I,
    max_clients: usize,
) -> HubClientRegistrationDecision
where
    I: IntoIterator<Item = (Vmac, DeviceUuid)>,
{
    let mut count = 0usize;
    let mut requested_vmac_owner = None;
    let mut existing_uuid_vmac = None;

    for (existing_vmac, existing_uuid) in existing_clients {
        count += 1;
        if existing_vmac == requested_vmac {
            requested_vmac_owner = Some(existing_uuid);
        }
        if existing_uuid == device_uuid {
            existing_uuid_vmac = Some(existing_vmac);
        }
    }

    if requested_vmac_owner.is_some_and(|owner_uuid| owner_uuid != device_uuid) {
        return HubClientRegistrationDecision::NakDuplicateVmac;
    }

    if let Some(old_vmac) = existing_uuid_vmac {
        return HubClientRegistrationDecision::Replace { old_vmac };
    }

    if count >= max_clients {
        HubClientRegistrationDecision::NakMaxClients
    } else {
        HubClientRegistrationDecision::Accept
    }
}

pub(super) async fn registered_client_matches_sink(
    clients: &Clients,
    registered_vmac: Vmac,
    sink: &Arc<Mutex<WsSink>>,
) -> bool {
    let map = clients.lock().await;
    registered_client_matches_sink_in_map(&map, registered_vmac, sink)
}

pub(super) fn registered_client_matches_sink_in_map(
    map: &HashMap<Vmac, HubClient>,
    registered_vmac: Vmac,
    sink: &Arc<Mutex<WsSink>>,
) -> bool {
    map.get(&registered_vmac)
        .is_some_and(|client| Arc::ptr_eq(&client.sink, sink))
}

pub(super) fn relay_limit_decision(
    npdu_len: usize,
    encoded_bvlc_len: usize,
    max_npdu: u16,
    max_bvlc: u16,
) -> RelayLimitDecision {
    if npdu_len > max_npdu as usize {
        RelayLimitDecision::DropMaxNpdu
    } else if encoded_bvlc_len > max_bvlc as usize {
        RelayLimitDecision::DropMaxBvlc
    } else {
        RelayLimitDecision::Send
    }
}

/// Build a BVLC-Result NAK message.
pub(super) fn build_bvlc_result_nak(
    message_id: u16,
    result_for: ScFunction,
    error_class: ErrorClass,
    error_code: ErrorCode,
) -> ScMessage {
    let error_class = error_class.to_raw().to_be_bytes();
    let error_code = error_code.to_raw().to_be_bytes();
    ScMessage {
        function: ScFunction::Result,
        message_id,
        originating_vmac: None,
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::from(vec![
            result_for.to_raw(),
            0x01, // NAK
            0x00, // error header marker
            error_class[0],
            error_class[1],
            error_code[0],
            error_code[1],
        ]),
    }
}

/// Send a hub-local NAK, when there is one, on this connection's socket
/// only. A failed write is ignored: the connection's retirement and its
/// Connect deadline own what happens to it next.
pub(super) async fn send_local_nak(sink: &Arc<Mutex<WsSink>>, nak: Option<ScMessage>) {
    let Some(nak) = nak else {
        return;
    };
    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &nak);
    let _ = sink.lock().await.send(Message::Binary(buf.freeze())).await;
}

/// Preserve the selected refusal's wire response outside the registration lock.
pub(super) async fn send_connect_nak(
    sink: &Arc<Mutex<WsSink>>,
    message_id: u16,
    error_class: ErrorClass,
    error_code: ErrorCode,
) {
    let result = build_bvlc_result_nak(
        message_id,
        ScFunction::ConnectRequest,
        error_class,
        error_code,
    );
    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &result);
    let _ = sink
        .lock()
        .await
        .send(Message::Binary(buf.to_vec().into()))
        .await;
}
