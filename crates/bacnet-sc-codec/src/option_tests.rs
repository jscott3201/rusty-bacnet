//! `ScOption::new` refuses what the wire cannot state, and the decoder
//! slices its payload out of the input (#2919).
use bacnet_types::error::Error;
use bytes::{Bytes, BytesMut};

use crate::{ScFunction, ScMessage, ScOption, decode_sc_message, encode_sc_message};

fn message(dest_options: Vec<ScOption>, payload: &'static [u8]) -> ScMessage {
    ScMessage {
        function: ScFunction::EncapsulatedNpdu,
        message_id: 0x0102,
        originating_vmac: None,
        destination_vmac: Some([0x02, 0, 0, 0, 0, 7]),
        dest_options,
        data_options: Vec::new(),
        payload: Bytes::from_static(payload),
    }
}

#[test]
fn an_option_type_outside_the_field_is_refused_not_masked() {
    for option_type in [0, 32, 33, 0x41, 0x80, 255] {
        let refused = ScOption::new(option_type, false, Vec::new());
        assert!(
            matches!(&refused, Err(Error::Range(_))),
            "type {option_type}: {refused:?}"
        );
    }
    for option_type in [1, 2, 30, 31] {
        let option = ScOption::new(option_type, true, vec![0xAA]).unwrap();
        assert_eq!(option.option_type(), option_type);
        assert!(option.must_understand());
        assert_eq!(option.data(), [0xAA]);
        assert_eq!(option.into_data(), vec![0xAA]);
    }
}

#[test]
fn option_data_over_the_length_field_is_refused_not_clamped() {
    for len in [65_536, 65_537, 100_000] {
        let refused = ScOption::new(31, false, vec![0; len]);
        assert!(
            matches!(&refused, Err(Error::Range(_))),
            "{len} octets: {:?}",
            refused.map(|option| option.data().len())
        );
    }
    assert_eq!(ScOption::MAX_DATA_LEN, 65_535);
}

/// The longest option the constructor takes is written whole: its length
/// field states every octet that follows, and it decodes back equal.
#[test]
fn the_longest_option_encodes_its_whole_length() {
    let option = ScOption::new(31, false, vec![0x5A; ScOption::MAX_DATA_LEN]).unwrap();
    let sent = message(vec![option], &[1, 0]);
    let mut wire = BytesMut::new();
    encode_sc_message(&mut wire, &sent);
    // Header, destination, marker, length, data, payload.
    assert_eq!(wire.len(), 4 + 6 + 1 + 2 + 65_535 + 2);
    assert_eq!(wire[10], 0x20 | 31);
    assert_eq!(wire[11..13], [0xFF, 0xFF]);
    assert_eq!(decode_sc_message(&wire.freeze()).unwrap(), sent);
}

#[test]
fn the_decoded_payload_is_a_slice_of_the_input() {
    let option = ScOption::new(2, false, vec![1, 2, 3]).unwrap();
    let mut wire = BytesMut::new();
    encode_sc_message(&mut wire, &message(vec![option], &[1, 0, 0x10, 0x08]));
    let wire = wire.freeze();
    let decoded = decode_sc_message(&wire).unwrap();

    assert_eq!(decoded.payload, [1, 0, 0x10, 0x08][..]);
    let payload_start = wire.len() - decoded.payload.len();
    assert_eq!(
        decoded.payload.as_ptr(),
        wire[payload_start..].as_ptr(),
        "the payload was copied out of the input"
    );
    // The slice keeps the octets alive after the input is dropped.
    drop(wire);
    assert_eq!(decoded.payload, [1, 0, 0x10, 0x08][..]);
}

/// An empty payload borrows nothing from the input, so a message without
/// one, such as a heartbeat, never keeps a receive buffer alive.
#[test]
fn an_empty_payload_shares_nothing() {
    let wire = Bytes::from(vec![0x0A, 0x00, 0x12, 0x34]);
    let decoded = decode_sc_message(&wire).unwrap();
    assert!(decoded.payload.is_empty());
    assert!(wire.is_unique(), "an empty payload held the input");
    drop(decoded);
}
