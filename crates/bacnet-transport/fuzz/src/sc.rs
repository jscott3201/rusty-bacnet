//! `sc_bvlc_decode`: a BACnet/SC BVLC message (Annex AB.2), its envelope
//! and every payload the transport reads, from any octets.
//!
//! - [`decode_sc_message`] gives what [`reference`] reads from the input
//!   with its own walk over the envelope's layout (function, control bits,
//!   message ID, the VMACs the control octet announces, then destination
//!   and data options, then the payload): the same verdict, and on success
//!   the same fields, option by option.
//! - An accepted message encodes back to the input, but for an option that
//!   sets its data flag with no data, which encodes without the flag: two
//!   octets shorter for each. The encoding decodes to an equal message and
//!   encodes again to itself.
//! - The scan for the first Must-Understand destination option, which reads
//!   the octets and not the decoded options, finds the option the decoded
//!   message has first, or none when it has none.
//! - [`decode_sc_bvlc_result`] reads a BVLC-Result's payload as
//!   [`result_reference`] does.
//! - Each admission check ([`crate::admission`]) passes exactly the messages
//!   whose envelope and payload its reference accepts, and one that refuses
//!   a Must-Understand option can find that option's marker in the octets.
//! - A connecting [`ScConnection`] takes a Connect-Accept exactly when it
//!   carries the request's message ID and the Connect check passes it,
//!   and then holds the hub's VMAC, UUID and
//!   limits from its payload; a connected one hands up an NPDU only from an
//!   Encapsulated-NPDU that passes every check its docs give, unchanged,
//!   with the source it names, and moves state only as the message's
//!   function says. `connected` restates the rules
//!   [`ScConnection::handle_received`]'s doc gives, so the harness pins
//!   that documented contract: a change to either shows here.
//!
//! libFuzzer stands in for the rest: no panic or overflow (the target builds
//! with debug assertions), no allocation past its limit.

use bacnet_sc_codec::admission::{
    connect_message_error, control_envelope_error, first_must_understand_destination_option_marker,
    missing_npdu_payload,
};
use bacnet_sc_codec::{
    BROADCAST_VMAC, ScBvlcResult, ScFunction, ScMessage, decode_sc_bvlc_result, decode_sc_message,
    encode_sc_message,
};
use bacnet_transport::sc::{ScConnection, ScConnectionState};
use bytes::{Bytes, BytesMut};

/// The most options one list may hold.
const MAX_OPTIONS: usize = 64;

/// One header option as the walk reads it: type, Must-Understand, data.
pub type HeaderOption<'a> = (u8, bool, &'a [u8]);

/// An envelope as [`reference`] reads it.
#[derive(Debug)]
pub struct Envelope<'a> {
    /// The function octet.
    pub function: u8,
    /// The message ID.
    pub message_id: u16,
    /// The originating VMAC.
    pub originating: Option<[u8; 6]>,
    /// The destination VMAC.
    pub destination: Option<[u8; 6]>,
    /// The destination options.
    pub dest_options: Vec<HeaderOption<'a>>,
    /// The data options.
    pub data_options: Vec<HeaderOption<'a>>,
    /// The payload.
    pub payload: &'a [u8],
    /// Options whose data flag is set with no data.
    pub empty_data: usize,
}

/// Runs every check on `input`.
pub fn check(input: &[u8]) {
    // The decoder slices its payload out of a shared buffer (#2919).
    let shared = Bytes::copy_from_slice(input);
    let decoded = decode_sc_message(&shared);
    assert_eq!(
        decoded.is_ok(),
        decode_sc_message(&shared).is_ok(),
        "decode isn't deterministic"
    );
    let expected = reference(input);
    let (msg, envelope) = match (decoded, expected) {
        (Ok(msg), Some(envelope)) => (msg, envelope),
        (Err(_), None) => return,
        (decoded, expected) => panic!("{input:02x?}: decoded {decoded:?}, expected {expected:?}"),
    };
    same_fields(&msg, &envelope);
    round_trip(input, &msg, envelope.empty_data);
    marker_scan(input, &msg);
    assert_eq!(
        decode_sc_bvlc_result(&msg).ok(),
        result_reference(&msg),
        "{msg:?}"
    );
    crate::admission::check(input, &msg);
    connect_accept(&msg);
    connected(&msg);
}

/// The envelope, walked from the layout without the crate's code.
pub fn reference(input: &[u8]) -> Option<Envelope<'_>> {
    let &[function, control, high, low] = input.first_chunk()?;
    if control & 0xF0 != 0 {
        return None;
    }
    let mut at = 4;
    let mut vmac = |present: bool| -> Option<Option<[u8; 6]>> {
        if !present {
            return Some(None);
        }
        let octets = input.get(at..at + 6)?;
        at += 6;
        Some(Some(octets.try_into().unwrap()))
    };
    let originating = vmac(control & 0x08 != 0)?;
    let destination = vmac(control & 0x04 != 0)?;
    let mut empty_data = 0;
    let mut dest_options = Vec::new();
    if control & 0x02 != 0 {
        dest_options = options(input, &mut at, &mut empty_data)?;
    }
    let mut data_options = Vec::new();
    if control & 0x01 != 0 {
        data_options = options(input, &mut at, &mut empty_data)?;
    }
    Some(Envelope {
        function,
        message_id: u16::from_be_bytes([high, low]),
        originating,
        destination,
        dest_options,
        data_options,
        payload: &input[at..],
        empty_data,
    })
}

/// One list of header options: each a marker (more-follows, Must-Understand
/// and data flags, then a type of 1 to 31), with a two-octet length and the
/// data when the data flag is set, until one without more-follows.
fn options<'a>(
    input: &'a [u8],
    at: &mut usize,
    empty: &mut usize,
) -> Option<Vec<HeaderOption<'a>>> {
    let mut list = Vec::new();
    loop {
        let marker = *input.get(*at)?;
        *at += 1;
        let option_type = marker & 0x1F;
        if option_type == 0 {
            return None;
        }
        let mut data: &[u8] = &[];
        if marker & 0x20 != 0 {
            let length = usize::from(u16::from_be_bytes(
                input.get(*at..*at + 2)?.try_into().unwrap(),
            ));
            *at += 2;
            data = input.get(*at..*at + length)?;
            *at += length;
            if length == 0 {
                *empty += 1;
            }
        }
        if list.len() == MAX_OPTIONS {
            return None;
        }
        list.push((option_type, marker & 0x40 != 0, data));
        if marker & 0x80 == 0 {
            return Some(list);
        }
    }
}

fn same_fields(msg: &ScMessage, envelope: &Envelope<'_>) {
    assert_eq!(msg.function.to_raw(), envelope.function);
    assert_eq!(msg.message_id, envelope.message_id);
    assert_eq!(msg.originating_vmac, envelope.originating);
    assert_eq!(msg.destination_vmac, envelope.destination);
    for (decoded, walked) in [
        (&msg.dest_options, &envelope.dest_options),
        (&msg.data_options, &envelope.data_options),
    ] {
        let decoded: Vec<HeaderOption<'_>> = decoded
            .iter()
            .map(|option| {
                (
                    option.option_type(),
                    option.must_understand(),
                    option.data(),
                )
            })
            .collect();
        assert_eq!(&decoded, walked);
    }
    assert_eq!(&msg.payload[..], envelope.payload);
}

fn encoded(msg: &ScMessage) -> Vec<u8> {
    let mut wire = BytesMut::new();
    encode_sc_message(&mut wire, msg);
    wire.to_vec()
}

fn round_trip(input: &[u8], msg: &ScMessage, empty_data: usize) {
    let wire = encoded(msg);
    assert_eq!(
        wire.len() + 2 * empty_data,
        input.len(),
        "{msg:?} encodes to {wire:02x?}"
    );
    if empty_data == 0 {
        assert_eq!(wire, input, "{msg:?} encodes to other octets");
    }
    let again =
        decode_sc_message(&Bytes::copy_from_slice(&wire)).expect("an encoded message decodes");
    assert_eq!(&again, msg, "a message changed through its encoding");
    assert_eq!(encoded(&again), wire);
}

/// The octet scan and the decoded options name the same first
/// Must-Understand destination option.
fn marker_scan(input: &[u8], msg: &ScMessage) {
    let marker = first_must_understand_destination_option_marker(input);
    let first = msg
        .dest_options
        .iter()
        .find(|option| option.must_understand());
    match (marker, first) {
        (Some(marker), Some(option)) => {
            assert_eq!(marker & 0x1F, option.option_type());
            assert_ne!(marker & 0x40, 0);
            if !option.data().is_empty() {
                assert_ne!(marker & 0x20, 0);
            }
        }
        (None, None) => {}
        (marker, first) => panic!("the scan found {marker:?}, the decoder {first:?}"),
    }
}

/// A BVLC-Result's payload, read from its layout: the function it answers
/// and a result code; nothing more for an ACK (0); for a NAK (1), the
/// marker of the option at fault, the error class and code, then UTF-8
/// details. No data options.
pub fn result_reference(msg: &ScMessage) -> Option<ScBvlcResult> {
    if msg.function != ScFunction::Result || !msg.data_options.is_empty() {
        return None;
    }
    let payload = &msg.payload[..];
    let result_for = ScFunction::from_raw(*payload.first()?);
    match *payload.get(1)? {
        0 if payload.len() == 2 => Some(ScBvlcResult::Ack { result_for }),
        1 if payload.len() >= 7 => Some(ScBvlcResult::Nak {
            result_for,
            error_header_marker: payload[2],
            error_class: u16::from_be_bytes([payload[3], payload[4]]),
            error_code: u16::from_be_bytes([payload[5], payload[6]]),
            error_details: String::from_utf8(payload[7..].to_vec()).ok()?,
        }),
        _ => None,
    }
}

/// The node's own VMAC and UUID in the connection checks.
const LOCAL_VMAC: [u8; 6] = [0x02, 0x10, 0x20, 0x30, 0x40, 0x50];
const LOCAL_UUID: [u8; 16] = [0x11; 16];
/// The hub's VMAC in the Connect-Accept that connects one.
const HUB_VMAC: [u8; 6] = [0x02, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE];

/// A connection that has sent its Connect-Request, and that request's ID.
fn connecting() -> (ScConnection, u16) {
    let mut connection = ScConnection::new(LOCAL_VMAC, LOCAL_UUID);
    let request = connection.build_connect_request();
    assert_eq!(connection.state, ScConnectionState::Connecting);
    (connection, request.message_id)
}

/// `msg` as the answer to a Connect-Request: taken exactly when it is a
/// Connect-Accept that carries the request's message ID and that the
/// Connect check passes, and then the connection holds what its payload
/// says; anything else leaves it connecting with no hub.
///
/// The low bit of the input's message ID picks which ID the answer
/// carries: an odd one is replaced by the request's, so the payload is
/// what decides; an even one is kept as the fuzzer chose it, so replies
/// to no request of ours are tried too.
fn connect_accept(msg: &ScMessage) {
    let (mut connection, id) = connecting();
    let mut answer = msg.clone();
    if msg.message_id & 1 != 0 {
        answer.message_id = id;
    }
    let taken = connection.handle_connect_accept(&answer);
    let expected = answer.function == ScFunction::ConnectAccept
        && answer.message_id == id
        && connect_message_error(&answer).is_none();
    assert_eq!(taken, expected, "{answer:?}");
    if !taken {
        assert_eq!(connection.state, ScConnectionState::Connecting);
        assert_eq!(connection.hub_vmac, None);
        return;
    }
    let payload = &answer.payload[..];
    assert_eq!(connection.state, ScConnectionState::Connected);
    assert_eq!(
        connection.hub_vmac.as_ref().map(|v| &v[..]),
        Some(&payload[..6])
    );
    assert_eq!(
        connection.hub_device_uuid.as_ref().map(|u| &u[..]),
        Some(&payload[6..22])
    );
    assert_eq!(
        connection.hub_max_bvlc_length,
        u16::from_be_bytes([payload[22], payload[23]])
    );
    assert_eq!(
        connection.hub_max_npdu_length,
        u16::from_be_bytes([payload[24], payload[25]])
    );
}

/// A connected connection, through a Connect-Accept built here.
fn connected_to_hub() -> ScConnection {
    let (mut connection, id) = connecting();
    let mut payload = HUB_VMAC.to_vec();
    payload.extend_from_slice(&[0x22; 16]);
    payload.extend_from_slice(&1600u16.to_be_bytes());
    payload.extend_from_slice(&1497u16.to_be_bytes());
    let accept = ScMessage {
        function: ScFunction::ConnectAccept,
        message_id: id,
        originating_vmac: None,
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: payload.into(),
    };
    assert!(connection.handle_connect_accept(&accept));
    connection
}

/// `msg` received on a connected connection.
fn connected(msg: &ScMessage) {
    let mut connection = connected_to_hub();
    let delivered = connection.handle_received(msg);
    let envelope_refused = control_envelope_error(msg).is_some();
    let source = msg
        .originating_vmac
        .filter(|vmac| *vmac != [0; 6] && *vmac != BROADCAST_VMAC);
    if msg.function == ScFunction::EncapsulatedNpdu {
        let deliverable = msg
            .destination_vmac
            .is_none_or(|vmac| vmac == BROADCAST_VMAC)
            && msg.payload.len() <= usize::from(connection.max_apdu_length)
            && source.is_some()
            && !missing_npdu_payload(msg);
        match delivered {
            Some((npdu, from)) => {
                assert!(deliverable, "{msg:?} delivered");
                assert_eq!(npdu, msg.payload);
                assert_eq!(Some(from), source);
            }
            None => assert!(!deliverable, "{msg:?} not delivered"),
        }
        assert_eq!(connection.state, ScConnectionState::Connected);
        return;
    }
    assert_eq!(delivered, None, "{msg:?} delivered");
    if envelope_refused {
        assert_eq!(connection.state, ScConnectionState::Connected, "{msg:?}");
        assert!(connection.disconnect_ack_to_send.is_none());
        return;
    }
    let state = connection.state;
    match msg.function {
        ScFunction::DisconnectRequest => {
            assert_eq!(state, ScConnectionState::Disconnected);
            let ack = connection
                .disconnect_ack_to_send
                .as_ref()
                .expect("a Disconnect-ACK to send");
            assert_eq!(ack.function, ScFunction::DisconnectAck);
            assert_eq!(ack.message_id, msg.message_id);
        }
        ScFunction::Result => {
            let stays = match decode_sc_bvlc_result(msg) {
                Ok(ScBvlcResult::Ack { .. }) => true,
                Ok(ScBvlcResult::Nak { result_for, .. }) => {
                    result_for == ScFunction::EncapsulatedNpdu
                        || (matches!(
                            result_for,
                            ScFunction::AddressResolution | ScFunction::AddressResolutionAck
                        ) && msg.originating_vmac.is_some())
                }
                Err(_) => false,
            };
            let expected = if stays {
                ScConnectionState::Connected
            } else {
                ScConnectionState::Disconnected
            };
            assert_eq!(state, expected, "{msg:?}");
        }
        _ => assert_eq!(state, ScConnectionState::Connected, "{msg:?}"),
    }
    if msg.function != ScFunction::DisconnectRequest {
        assert!(connection.disconnect_ack_to_send.is_none());
    }
}
