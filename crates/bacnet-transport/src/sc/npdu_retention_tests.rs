//! An NPDU the node hands on does not hold the socket's receive buffer
//! (#2919). `decode_sc_message` slices its payload out of the received
//! message, which a WebSocket driver may itself have sliced out of a larger
//! buffer; the NPDU outlives the message, in the receive queue and above
//! it, so the connection gives it an allocation of its own.
use super::*;
use crate::sc::ScConnection;
use crate::sc_frame::{decode_sc_message, encode_sc_message};
use bytes::BytesMut;

const HUB: Vmac = [0x10; 6];
const NODE: Vmac = [0x02, 0, 0, 0, 0, 0x22];
const PEER: Vmac = [0x02, 0, 0, 0, 0, 0x33];

fn encoded(message: &ScMessage) -> Bytes {
    let mut wire = BytesMut::new();
    encode_sc_message(&mut wire, message);
    wire.freeze()
}

fn connected() -> ScConnection {
    let mut connection = ScConnection::new(NODE, [0x22; 16]);
    let request = connection.build_connect_request();
    let mut payload = HUB.to_vec();
    payload.extend_from_slice(&[0x11; 16]);
    payload.extend_from_slice(&1476u16.to_be_bytes());
    payload.extend_from_slice(&1476u16.to_be_bytes());
    let accept = ScMessage {
        function: ScFunction::ConnectAccept,
        message_id: request.message_id,
        originating_vmac: None,
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::from(payload),
    };
    assert!(connection.handle_connect_accept(&decode_sc_message(&encoded(&accept)).unwrap()));
    connection
}

/// One received message as a driver hands it over: a short slice at the
/// front of a receive buffer many times its size.
fn in_a_receive_buffer(message: &ScMessage) -> Bytes {
    let mut buffer = BytesMut::with_capacity(64 * 1024);
    encode_sc_message(&mut buffer, message);
    let len = buffer.len();
    buffer.resize(64 * 1024, 0);
    buffer.freeze().slice(..len)
}

fn npdu_message(origin: Option<Vmac>) -> ScMessage {
    ScMessage {
        function: ScFunction::EncapsulatedNpdu,
        message_id: 9,
        originating_vmac: origin,
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::from_static(&[1, 0, 0x10, 0x08]),
    }
}

#[test]
fn a_hub_npdu_handed_on_does_not_hold_the_receive_buffer() {
    let mut connection = connected();
    let wire = in_a_receive_buffer(&npdu_message(Some(PEER)));
    let message = decode_sc_message(&wire).unwrap();
    // The decoded payload is the slice; that is the point of the decoder.
    assert!(!wire.is_unique());

    let (npdu, source) = connection.handle_received(&message).unwrap();
    assert_eq!((&npdu[..], source), (&[1, 0, 0x10, 0x08][..], PEER));
    drop(message);
    assert!(
        wire.is_unique(),
        "the NPDU handed on still holds the 64 KiB receive buffer"
    );
    assert_eq!(npdu, [1, 0, 0x10, 0x08][..]);
}

#[cfg(feature = "sc-tls")]
#[test]
fn a_direct_npdu_handed_on_does_not_hold_the_receive_buffer() {
    let wire = in_a_receive_buffer(&npdu_message(None));
    let message = decode_sc_message(&wire).unwrap();
    let npdu = direct_npdu(&message, 1497).unwrap();
    drop(message);
    assert!(
        wire.is_unique(),
        "the NPDU handed on still holds the 64 KiB receive buffer"
    );
    assert_eq!(npdu, [1, 0, 0x10, 0x08][..]);
}
