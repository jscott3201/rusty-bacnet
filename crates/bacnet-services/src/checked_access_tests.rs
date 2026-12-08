//! Malformed input at the service sites that once indexed their data
//! (#2916): each is refused with the error given before.

use bacnet_encoding::tags::MAX_CONTEXT_NESTING_DEPTH;
use bacnet_types::enums::RejectReason;
use bacnet_types::error::{DecodingKind, Error};

use crate::file::AtomicReadFileAck;
use crate::list_manipulation::ListElementRequest;
use crate::read_range::ReadRangeAck;
use crate::wpm::WritePropertyMultipleRequest;
use crate::write_group::WriteGroupRequest;

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

fn too_short(error: &Error) -> Option<(usize, usize)> {
    match *error {
        Error::BufferTooShort { need, have } => Some((need, have)),
        _ => None,
    }
}

/// Analog input 1.
const OBJECT: &[u8] = &[0x0C, 0x00, 0x00, 0x00, 0x01];
/// Present_Value.
const PROPERTY: &[u8] = &[0x19, 0x55];

#[test]
fn read_range_result_flags_are_three_bits_in_one_octet() {
    let ack = |flags: &[u8]| cat(&[OBJECT, PROPERTY, flags, &[0x49, 0x00, 0x5E, 0x5F]]);

    let decoded = ReadRangeAck::decode(&ack(&[0x3A, 0x05, 0xA0])).unwrap();
    assert_eq!(decoded.result_flags, (true, false, true));
    let decoded = ReadRangeAck::decode(&ack(&[0x3A, 0x05, 0x40])).unwrap();
    assert_eq!(decoded.result_flags, (false, true, false));

    let refused: &[&[u8]] = &[
        // No octet of bits, and two.
        &[0x39, 0x05],
        &[0x3B, 0x05, 0xE0, 0x00],
        // A padding bit set, and the wrong count of unused bits.
        &[0x3A, 0x05, 0xE1],
        &[0x3A, 0x04, 0xE0],
        &[0x3A, 0x06, 0xC0],
    ];
    for flags in refused {
        let error = ReadRangeAck::decode(&ack(flags)).unwrap_err();
        assert_eq!(
            error.decode_fault(),
            Some((7, DecodingKind::InvalidEncoding)),
            "{flags:02x?}"
        );
    }
    // Not even the count of unused bits.
    assert!(ReadRangeAck::decode(&ack(&[0x38])).is_err());
}

#[test]
fn an_atomic_read_file_ack_opens_with_a_boolean_of_zero_or_one() {
    for first in [0x12, 0x13, 0x14] {
        let error = AtomicReadFileAck::decode(&[first, 0x00, 0x00]).unwrap_err();
        assert_eq!(
            error.decode_fault(),
            Some((0, DecodingKind::InvalidEncoding)),
            "{first:#04x}"
        );
    }
    let error = AtomicReadFileAck::decode(&[]).unwrap_err();
    assert_eq!(error.decode_fault(), Some((0, DecodingKind::Missing)));
    // A well-formed Boolean gets past the first member.
    let error = AtomicReadFileAck::decode(&[0x11]).unwrap_err();
    assert_eq!(error.decode_fault(), Some((1, DecodingKind::Missing)));
}

#[test]
fn list_elements_nest_to_the_shared_limit_and_no_deeper() {
    let request = |inside: usize| {
        let mut data = cat(&[OBJECT, PROPERTY, &[0x3E]]);
        data.extend(core::iter::repeat_n(0x0E, inside));
        data.extend(core::iter::repeat_n(0x0F, inside));
        data.push(0x3F);
        data
    };
    // The service's own frame is the first of the limit.
    let inside = MAX_CONTEXT_NESTING_DEPTH - 1;
    let decoded = ListElementRequest::decode(&request(inside)).unwrap();
    assert_eq!(decoded.list_of_elements.len(), 2 * inside);

    let error = ListElementRequest::decode(&request(inside + 1)).unwrap_err();
    assert_eq!(
        error.decode_fault().map(|(_, kind)| kind),
        Some(DecodingKind::InvalidTag)
    );

    // A closing tag for a frame the elements didn't open.
    let crossed = cat(&[OBJECT, PROPERTY, &[0x3E, 0x0E, 0x1F, 0x3F]]);
    let error = ListElementRequest::decode(&crossed).unwrap_err();
    assert_eq!(
        error.decode_fault().map(|(_, kind)| kind),
        Some(DecodingKind::InvalidTag)
    );
}

#[test]
fn a_write_property_multiple_object_identifier_is_four_octets_in_the_data() {
    let value: &[u8] = &[0x44, 0x3F, 0x80, 0x00, 0x00];
    let whole = cat(&[OBJECT, &[0x1E], &[0x09, 0x55, 0x2E], value, &[0x2F, 0x1F]]);
    let decoded = WritePropertyMultipleRequest::decode(&whole).unwrap();
    let [spec] = &decoded.list_of_write_access_specs[..] else {
        panic!("one object");
    };
    assert_eq!(spec.object_identifier.instance_number(), 1);
    let [property] = &spec.list_of_properties[..] else {
        panic!("one property");
    };
    assert_eq!(property.value, value);

    // The identifier's contents run out: a member the request lacks.
    for len in 1..OBJECT.len() {
        let error = WritePropertyMultipleRequest::decode(&OBJECT[..len]).unwrap_err();
        assert_eq!(
            error.reject_reason(),
            Some(RejectReason::MISSING_REQUIRED_PARAMETER),
            "{len} octets"
        );
    }
    // All there, at another length.
    let error = WritePropertyMultipleRequest::decode(&[0x0B, 0x00, 0x00, 0x01]).unwrap_err();
    assert_eq!(
        error.reject_reason(),
        Some(RejectReason::INVALID_DATA_ENCODING)
    );
    assert!(matches!(error, Error::Decoding(_)));
}

#[test]
fn a_write_group_value_is_kept_whole_or_refused() {
    let value: &[u8] = &[0x44, 0x3F, 0x80, 0x00, 0x00];
    let request =
        |value: &[u8]| cat(&[&[0x09, 0x01, 0x19, 0x08, 0x2E, 0x09, 0x05], value, &[0x2F]]);
    let decoded = WriteGroupRequest::decode(&request(value)).unwrap();
    let [change] = &decoded.change_list[..] else {
        panic!("one channel");
    };
    assert_eq!(change.channel, 5);
    assert_eq!(change.value, value);

    // A value whose contents run into the closing tag and past the end.
    let error = WriteGroupRequest::decode(&request(&value[..3])).unwrap_err();
    assert_eq!(too_short(&error), Some((12, 11)));

    // The request cut at each length: `Some(need)` is a buffer too short
    // for `need` octets, `None` a field missing where the data stops.
    let cut = request(value);
    let missing = DecodingKind::Missing;
    let invalid = DecodingKind::InvalidEncoding;
    let refusals = [
        (None, missing),
        (Some(2), missing),
        (None, missing),
        (Some(4), missing),
        (None, invalid),
        (None, invalid),
        (Some(7), missing),
        (None, invalid),
        (Some(12), missing),
        (Some(12), missing),
        (Some(12), missing),
        (Some(12), missing),
        (None, invalid),
    ];
    assert_eq!(refusals.len(), cut.len());
    for (len, (need, kind)) in refusals.into_iter().enumerate() {
        let error = WriteGroupRequest::decode(&cut[..len]).unwrap_err();
        match need {
            Some(need) => assert_eq!(too_short(&error), Some((need, len)), "{len}"),
            None => assert_eq!(error.decode_fault(), Some((len, kind)), "{len}"),
        }
    }
}
