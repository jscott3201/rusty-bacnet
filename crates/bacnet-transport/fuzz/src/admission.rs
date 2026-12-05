//! The receive-admission checks on a decoded BACnet/SC message, against
//! [`expected`]: a table of each function's envelope and payload shape
//! (Annex AB.2) read with the precedence the checks document. Data options
//! (and for Connect and the control messages, VMACs) first; then the
//! payload's length; then its fields; then a Must-Understand destination
//! option, as no destination option is understood.

use bacnet_transport::sc_frame::admission::{
    address_resolution_message_error, advertisement_message_error, connect_message_error,
    control_envelope_error, first_must_understand_destination_option_marker, is_valid_wss_uri,
    missing_npdu_payload, proprietary_message_error,
};
use bacnet_transport::sc_frame::{ScFunction, ScMessage};
use bacnet_types::enums::ErrorCode;

/// Which check reads a function's messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    /// Heartbeat and Disconnect, requests and ACKs.
    Control,
    /// Connect-Request and Connect-Accept.
    Connect,
    /// Advertisement and Advertisement-Solicitation.
    Advertisement,
    /// Address-Resolution and its ACK.
    AddressResolution,
    /// Proprietary-Message.
    Proprietary,
}

/// What a payload must be.
#[derive(Debug, Clone, Copy)]
enum Payload {
    /// Nothing.
    Absent,
    /// Exactly this many octets.
    Exactly(usize),
    /// At least this many octets.
    AtLeast(usize),
    /// A list of secure WebSocket URIs, one space apart, or nothing.
    UriList,
}

/// The check for `function`, whether VMACs are refused, and the payload.
fn shape(function: ScFunction) -> Option<(Check, bool, Payload)> {
    Some(match function {
        ScFunction::HeartbeatRequest
        | ScFunction::HeartbeatAck
        | ScFunction::DisconnectRequest
        | ScFunction::DisconnectAck => (Check::Control, true, Payload::Absent),
        ScFunction::ConnectRequest | ScFunction::ConnectAccept => {
            (Check::Connect, true, Payload::Exactly(26))
        }
        ScFunction::Advertisement => (Check::Advertisement, false, Payload::Exactly(6)),
        ScFunction::AdvertisementSolicitation => (Check::Advertisement, false, Payload::Absent),
        ScFunction::AddressResolution => (Check::AddressResolution, false, Payload::Absent),
        ScFunction::AddressResolutionAck => (Check::AddressResolution, false, Payload::UriList),
        ScFunction::ProprietaryMessage => (Check::Proprietary, false, Payload::AtLeast(3)),
        _ => return None,
    })
}

/// The check that refuses `msg` and the error it gives, or `None` when
/// every check passes it.
pub fn expected(msg: &ScMessage) -> Option<(Check, ErrorCode)> {
    let (check, no_vmacs, payload) = shape(msg.function)?;
    let has_vmac = msg.originating_vmac.is_some() || msg.destination_vmac.is_some();
    let octets = &msg.payload[..];
    let refusal = if !msg.data_options.is_empty() || (no_vmacs && has_vmac) {
        Some(ErrorCode::PARAMETER_OUT_OF_RANGE)
    } else {
        match payload {
            Payload::Absent if !octets.is_empty() => Some(ErrorCode::INCONSISTENT_PARAMETERS),
            Payload::Absent => None,
            Payload::Exactly(_) | Payload::AtLeast(_) if octets.is_empty() => {
                Some(ErrorCode::PAYLOAD_EXPECTED)
            }
            Payload::Exactly(length) | Payload::AtLeast(length) if octets.len() < length => {
                Some(ErrorCode::MESSAGE_INCOMPLETE)
            }
            Payload::Exactly(length) if octets.len() > length => {
                Some(ErrorCode::INCONSISTENT_PARAMETERS)
            }
            Payload::Exactly(_) | Payload::AtLeast(_) => fields(check, octets),
            Payload::UriList => uri_list(octets),
        }
    };
    let refusal = refusal.or_else(|| {
        msg.dest_options
            .iter()
            .any(|option| option.must_understand)
            .then_some(ErrorCode::HEADER_NOT_UNDERSTOOD)
    });
    refusal.map(|code| (check, code))
}

/// A payload of the right length whose fields are out of range: a Connect
/// with a reserved VMAC, a nil UUID or a zero limit; an Advertisement with a
/// hub status past 2 or an accept-direct flag past 1.
fn fields(check: Check, octets: &[u8]) -> Option<ErrorCode> {
    let out_of_range = match check {
        Check::Connect => {
            let vmac = &octets[..6];
            vmac == [0; 6]
                || vmac == [0xFF; 6]
                || octets[6..22] == [0; 16]
                || octets[22..24] == [0; 2]
                || octets[24..26] == [0; 2]
        }
        Check::Advertisement => octets[0] > 2 || octets[1] > 1,
        _ => false,
    };
    out_of_range.then_some(ErrorCode::PARAMETER_OUT_OF_RANGE)
}

/// An Address-Resolution-ACK's list: not UTF-8, or an empty entry, is
/// inconsistent; an entry that is not a `wss://` URI with a host, in
/// visible ASCII, is out of range.
fn uri_list(octets: &[u8]) -> Option<ErrorCode> {
    if octets.is_empty() {
        return None;
    }
    let Ok(text) = std::str::from_utf8(octets) else {
        return Some(ErrorCode::INCONSISTENT_PARAMETERS);
    };
    let entries: Vec<&str> = text.split(' ').collect();
    if entries.iter().any(|entry| entry.is_empty()) {
        return Some(ErrorCode::INCONSISTENT_PARAMETERS);
    }
    if entries.iter().any(|entry| !wss_uri(entry)) {
        return Some(ErrorCode::PARAMETER_OUT_OF_RANGE);
    }
    None
}

/// A secure WebSocket URI: visible ASCII only, the scheme in any case, and
/// a host before any path, query or fragment.
pub fn wss_uri(entry: &str) -> bool {
    let octets = entry.as_bytes();
    octets.iter().all(u8::is_ascii_graphic)
        && octets.len() > 6
        && octets[..6].eq_ignore_ascii_case(b"wss://")
        && !matches!(octets[6], b'/' | b'?' | b'#')
}

/// Every check on `msg`, decoded from `input`, against [`expected`].
pub fn check(input: &[u8], msg: &ScMessage) {
    let expected = expected(msg);
    let refused_by = |check: Check| match expected {
        Some((by, code)) if by == check => Some(code),
        _ => None,
    };
    assert_eq!(
        control_envelope_error(msg),
        refused_by(Check::Control),
        "{msg:?}"
    );
    assert_eq!(
        connect_message_error(msg),
        refused_by(Check::Connect),
        "{msg:?}"
    );
    assert_eq!(
        advertisement_message_error(msg),
        refused_by(Check::Advertisement),
        "{msg:?}"
    );
    assert_eq!(
        address_resolution_message_error(msg),
        refused_by(Check::AddressResolution),
        "{msg:?}"
    );
    assert_eq!(
        proprietary_message_error(msg),
        refused_by(Check::Proprietary),
        "{msg:?}"
    );
    assert_eq!(
        missing_npdu_payload(msg),
        msg.function == ScFunction::EncapsulatedNpdu && msg.payload.is_empty()
    );
    // A Must-Understand refusal answers with the option's marker, which
    // only the octets still hold: the scan finds one for every such refusal.
    if let Some((_, ErrorCode::HEADER_NOT_UNDERSTOOD)) = expected {
        let marker = first_must_understand_destination_option_marker(input)
            .expect("a Must-Understand refusal with no marker in the octets");
        assert_ne!(marker & 0x40, 0);
    }
    // The URI check, on every entry of a UTF-8 payload and on all of it.
    if let Ok(text) = std::str::from_utf8(&msg.payload) {
        assert_eq!(is_valid_wss_uri(text), wss_uri(text), "{text:?}");
        for entry in text.split(' ') {
            assert_eq!(is_valid_wss_uri(entry), wss_uri(entry), "{entry:?}");
        }
    }
}
