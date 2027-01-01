//! The three event-transition bits of a GetEventInformation summary: one
//! octet of bits after a count of five unused, or the member is refused.

use bacnet_types::bitstring::EventTransitionBits;
use bacnet_types::error::DecodingKind;

use super::decode_event_transition_bits;

const FIELD: &str = "acknowledgedTransitions";

#[test]
fn three_bits_decode_in_wire_order() {
    let (bits, end) = decode_event_transition_bits(&[0x2A, 0x05, 0xE0], 0, 2, FIELD).unwrap();
    assert_eq!(bits, EventTransitionBits::all());
    assert_eq!(end, 3);
    let (bits, _) = decode_event_transition_bits(&[0x2A, 0x05, 0x80], 0, 2, FIELD).unwrap();
    assert_eq!(bits, EventTransitionBits::TO_OFFNORMAL);
    let (bits, _) = decode_event_transition_bits(&[0x2A, 0x05, 0x20], 0, 2, FIELD).unwrap();
    assert_eq!(bits, EventTransitionBits::TO_NORMAL);
    let (bits, _) = decode_event_transition_bits(&[0x2A, 0x05, 0x00], 0, 2, FIELD).unwrap();
    assert_eq!(bits, EventTransitionBits::empty());
}

#[test]
fn any_other_shape_is_refused_at_the_member() {
    let refused: &[&[u8]] = &[
        // No contents, the unused count alone, and two octets of bits.
        &[0x28],
        &[0x29, 0x05],
        &[0x2B, 0x05, 0xE0, 0x00],
        // The wrong count of unused bits, and a padding bit set.
        &[0x2A, 0x04, 0xE0],
        &[0x2A, 0x06, 0xC0],
        &[0x2A, 0x05, 0xE1],
        &[0x2A, 0x05, 0x10],
    ];
    for member in refused {
        let mut data = vec![0x00];
        data.extend_from_slice(member);
        let error = decode_event_transition_bits(&data, 1, 2, FIELD).unwrap_err();
        assert_eq!(
            error.decode_fault(),
            Some((1, DecodingKind::InvalidEncoding)),
            "{member:02x?}"
        );
    }
}
