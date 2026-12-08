//! Malformed input at the sites that once indexed their data (#2916): each
//! read past the end, bad tag and deep nesting is refused with the error the
//! decoder gave before, and the reworked value readers give the same values.

use bacnet_types::error::{DecodingKind, Error};
use bacnet_types::primitives::{BACnetTimeStamp, PropertyValue};
use bytes::Bytes;

use crate::apdu::header::ApduHeader;
use crate::apdu::{Apdu, decode_apdu};
use crate::primitives;
use crate::sink::SinkFull;
use crate::tags::tree::{TagReader, TagTreeFault};
use crate::tags::{self, MAX_CONTEXT_NESTING_DEPTH};

/// The offset and kind of a decoding error.
fn fault(error: &Error) -> Option<(usize, DecodingKind)> {
    error.decode_fault()
}

fn too_short(error: &Error) -> Option<(usize, usize)> {
    match *error {
        Error::BufferTooShort { need, have } => Some((need, have)),
        _ => None,
    }
}

#[test]
fn a_tag_header_cut_short_is_missing_where_it_stops() {
    let cases: &[(&[u8], usize, usize)] = &[
        // No initial octet, at the start and past the end.
        (&[], 0, 0),
        (&[0x21], 5, 5),
        // An extended tag number, a length octet, and each wider length.
        (&[0xF9], 0, 1),
        (&[0x0D], 0, 1),
        (&[0x0D, 254], 0, 2),
        (&[0x0D, 254, 0x01], 0, 2),
        (&[0x0D, 255], 0, 2),
        (&[0x0D, 255, 0x00, 0x01, 0x00], 0, 2),
        (&[0xF5, 0x20, 255, 0x00, 0x01, 0x00], 0, 3),
    ];
    for &(data, offset, at) in cases {
        let error = tags::decode_tag(data, offset).unwrap_err();
        assert_eq!(
            fault(&error),
            Some((at, DecodingKind::Missing)),
            "{data:02x?} at {offset}"
        );
    }
}

#[test]
fn a_frame_takes_the_nesting_limit_and_refuses_one_more() {
    // The frame the caller opened counts as the first.
    let inside = MAX_CONTEXT_NESTING_DEPTH - 1;
    let mut data = vec![0x1E; inside];
    data.extend(core::iter::repeat_n(0x1F, inside));
    data.push(0x0F);
    let (value, end) = tags::extract_context_value(&data, 0, 0).unwrap();
    assert_eq!(value.len(), 2 * inside);
    assert_eq!(end, data.len());

    let too_deep = vec![0x1E; MAX_CONTEXT_NESTING_DEPTH];
    let error = tags::extract_context_value(&too_deep, 0, 0).unwrap_err();
    assert_eq!(fault(&error), Some((inside, DecodingKind::InvalidTag)));
}

#[test]
fn a_frame_refuses_the_wrong_closing_tag_and_a_missing_one() {
    let error = tags::extract_context_value(&[0x1E, 0x2F], 0, 0).unwrap_err();
    assert_eq!(fault(&error), Some((1, DecodingKind::InvalidTag)));
    // The outer frame's own tag closes nothing while an inner one is open.
    let error = tags::extract_context_value(&[0x1E, 0x0F], 0, 0).unwrap_err();
    assert_eq!(fault(&error), Some((1, DecodingKind::InvalidTag)));

    let error = tags::extract_context_value(&[0x21, 0x05], 0, 0).unwrap_err();
    assert_eq!(fault(&error), Some((0, DecodingKind::Missing)));
    let error = tags::extract_context_value(&[], 0, 0).unwrap_err();
    assert_eq!(fault(&error), Some((0, DecodingKind::Missing)));
    // A start past the end is a missing closing tag too, not a bad slice.
    let error = tags::extract_context_value(&[0x0F], 4, 0).unwrap_err();
    assert_eq!(fault(&error), Some((4, DecodingKind::Missing)));

    // A member whose contents run past the end.
    let error = tags::extract_context_value(&[0x22, 0x05], 0, 0).unwrap_err();
    assert_eq!(too_short(&error), Some((3, 2)));
}

#[test]
fn a_raw_frame_ends_at_its_closing_octets_or_is_unclosed() {
    assert_eq!(
        tags::extract_raw_context(&[0xAA, 0x3F, 0x55], 0, 3).unwrap(),
        (&[0xAA][..], 2)
    );
    // A wide tag closes with two octets; one alone doesn't close it.
    assert_eq!(
        tags::extract_raw_context(&[0xAA, 0xFF, 0x0F], 0, 15).unwrap(),
        (&[0xAA][..], 3)
    );
    for (data, start) in [(&[0xAA, 0xFF][..], 0), (&[][..], 0), (&[0x3F][..], 3)] {
        let error = tags::extract_raw_context(data, start, 15).unwrap_err();
        assert_eq!(fault(&error), Some((start, DecodingKind::Missing)));
    }
}

#[test]
fn the_tag_reader_stops_at_the_nesting_limit_and_at_a_stray_closing_tag() {
    let deep = vec![0x0E; MAX_CONTEXT_NESTING_DEPTH + 1];
    let mut reader = TagReader::new(&deep);
    let opened = reader.by_ref().take_while(Result::is_ok).count();
    assert_eq!(opened, MAX_CONTEXT_NESTING_DEPTH);
    assert_eq!(reader.depth(), MAX_CONTEXT_NESTING_DEPTH);
    let error = TagReader::new(&deep).find_map(Result::err).unwrap();
    assert_eq!(
        (error.fault, error.offset),
        (TagTreeFault::TooDeep, MAX_CONTEXT_NESTING_DEPTH)
    );

    let error = TagReader::new(&[0x0F]).find_map(Result::err).unwrap();
    let stray = TagTreeFault::UnmatchedClosing {
        number: 0,
        open: None,
    };
    assert_eq!((error.fault, error.offset), (stray, 0));
    let error = TagReader::new(&[0x1E, 0x0F]).find_map(Result::err).unwrap();
    let crossed = TagTreeFault::UnmatchedClosing {
        number: 0,
        open: Some(1),
    };
    assert_eq!((error.fault, error.offset), (crossed, 1));

    // The innermost open frame is the one reported unclosed.
    let error = TagReader::new(&[0x0E, 0x1E]).find_map(Result::err).unwrap();
    assert_eq!(
        (error.fault, error.offset),
        (TagTreeFault::Unclosed { number: 1 }, 1)
    );
}

/// How a PDU cut inside its header is refused.
#[derive(Debug, PartialEq, Clone, Copy)]
enum Cut {
    /// `BufferTooShort` asking for this many octets.
    Need(usize),
    /// A decoding error of this kind at this offset.
    At(usize, DecodingKind),
}

const EMPTY: Cut = Cut::At(0, DecodingKind::InvalidEncoding);

/// One PDU of each type, with the refusal of each prefix shorter than its
/// fixed header, from no octets up: a prefix that long or longer decodes.
const PDUS: &[(&[u8], &[Cut])] = &[
    // Confirmed-Request, unsegmented then segmented: the segmented one is
    // refused where its sequence number and window size start.
    (
        &[
            0x00, 0x05, 0x01, 0x0C, 0x0C, 0x02, 0x00, 0x00, 0x01, 0x19, 0x55,
        ],
        &[EMPTY, Cut::Need(4), Cut::Need(4), Cut::Need(4)],
    ),
    (
        &[0x0C, 0x05, 0x01, 0x00, 0x04, 0x0C, 0xAA],
        &[
            EMPTY,
            Cut::Need(4),
            Cut::Need(4),
            Cut::Need(4),
            Cut::At(3, DecodingKind::InvalidEncoding),
            Cut::At(3, DecodingKind::InvalidEncoding),
        ],
    ),
    // Unconfirmed-Request and SimpleACK.
    (&[0x10, 0x08], &[EMPTY, Cut::Need(2)]),
    (&[0x20, 0x01, 0x0F], &[EMPTY, Cut::Need(3), Cut::Need(3)]),
    // ComplexACK, unsegmented then segmented.
    (
        &[0x30, 0x01, 0x0C, 0xAA],
        &[EMPTY, Cut::Need(3), Cut::Need(3)],
    ),
    (
        &[0x3C, 0x01, 0x00, 0x04, 0x0C, 0xAA],
        &[
            EMPTY,
            Cut::Need(3),
            Cut::Need(3),
            Cut::At(2, DecodingKind::InvalidEncoding),
            Cut::At(2, DecodingKind::InvalidEncoding),
        ],
    ),
    // SegmentACK, then an Error: its code's tag is missing after the class,
    // and its code's contents are one octet short.
    (
        &[0x40, 0x01, 0x00, 0x04],
        &[EMPTY, Cut::Need(4), Cut::Need(4), Cut::Need(4)],
    ),
    (
        &[0x50, 0x01, 0x0C, 0x91, 0x02, 0x91, 0x20],
        &[
            EMPTY,
            Cut::Need(5),
            Cut::Need(5),
            Cut::Need(5),
            Cut::Need(5),
            Cut::At(5, DecodingKind::Missing),
            Cut::Need(7),
        ],
    ),
    // Reject and Abort.
    (&[0x60, 0x01, 0x04], &[EMPTY, Cut::Need(3), Cut::Need(3)]),
    (&[0x71, 0x01, 0x04], &[EMPTY, Cut::Need(3), Cut::Need(3)]),
];

#[test]
fn an_apdu_cut_inside_its_header_is_refused_at_every_length() {
    for &(pdu, cuts) in PDUS {
        for len in 0..=pdu.len() {
            let decoded = decode_apdu(Bytes::copy_from_slice(&pdu[..len]));
            let Some(&cut) = cuts.get(len) else {
                assert!(decoded.is_ok(), "{pdu:02x?} cut to {len}: {decoded:?}");
                continue;
            };
            let error = decoded.unwrap_err();
            let refused = match too_short(&error) {
                Some((need, have)) => {
                    assert_eq!(have, len, "{pdu:02x?} cut to {len}");
                    Cut::Need(need)
                }
                None => {
                    let (offset, kind) = fault(&error).unwrap();
                    Cut::At(offset, kind)
                }
            };
            assert_eq!(refused, cut, "{pdu:02x?} cut to {len}");
        }
    }
}

#[test]
fn an_apdu_cut_short_keeps_its_error() {
    let short = |data: &[u8]| decode_apdu(Bytes::copy_from_slice(data)).unwrap_err();

    assert_eq!(fault(&short(&[])), Some((0, DecodingKind::InvalidEncoding)));
    assert_eq!(too_short(&short(&[0x00, 0x05, 0x01])), Some((4, 3)));
    assert_eq!(too_short(&short(&[0x10])), Some((2, 1)));
    assert_eq!(too_short(&short(&[0x20, 0x01])), Some((3, 2)));
    assert_eq!(too_short(&short(&[0x30, 0x01])), Some((3, 2)));
    assert_eq!(too_short(&short(&[0x40, 0x01, 0x00])), Some((4, 3)));
    assert_eq!(too_short(&short(&[0x50, 0x01, 0x0C, 0x91])), Some((5, 4)));
    assert_eq!(too_short(&short(&[0x60, 0x01])), Some((3, 2)));
    assert_eq!(too_short(&short(&[0x70, 0x01])), Some((3, 2)));

    // A segmented PDU without room for its sequence number and window size
    // is refused where those fields start.
    let error = short(&[0x0C, 0x05, 0x01, 0x00, 0x04]);
    assert_eq!(fault(&error), Some((3, DecodingKind::InvalidEncoding)));
    let error = short(&[0x3C, 0x01, 0x00, 0x04]);
    assert_eq!(fault(&error), Some((2, DecodingKind::InvalidEncoding)));

    // An Error whose class or code says it is longer than what is left.
    let error = short(&[0x50, 0x01, 0x0C, 0x92, 0x02]);
    assert_eq!(too_short(&error), Some((6, 5)));
    let error = short(&[0x50, 0x01, 0x0C, 0x91, 0x02, 0x92, 0x20]);
    assert_eq!(too_short(&error), Some((8, 7)));
}

#[test]
fn a_segmented_request_reads_its_fields_from_their_places() {
    let pdu = Bytes::from_static(&[0x0C, 0x05, 0x07, 0x09, 0x04, 0x0C, 0xAA]);
    let Apdu::ConfirmedRequest(request) = decode_apdu(pdu).unwrap() else {
        panic!("not a Confirmed-Request");
    };
    assert_eq!(request.invoke_id, 7);
    assert_eq!(request.sequence_number, Some(9));
    assert_eq!(request.proposed_window_size, Some(4));
    assert_eq!(request.service_choice.to_raw(), 0x0C);
    assert_eq!(&request.service_request[..], [0xAA]);

    let pdu = Bytes::from_static(&[0x3C, 0x07, 0x09, 0x04, 0x0C, 0xAA]);
    let Apdu::ComplexAck(ack) = decode_apdu(pdu).unwrap() else {
        panic!("not a ComplexACK");
    };
    assert_eq!(ack.invoke_id, 7);
    assert_eq!(ack.sequence_number, Some(9));
    assert_eq!(ack.proposed_window_size, Some(4));
    assert_eq!(ack.service_choice.to_raw(), 0x0C);
    assert_eq!(&ack.service_ack[..], [0xAA]);

    let pdu = Bytes::from_static(&[0x43, 0x07, 0x09, 0x04]);
    let Apdu::SegmentAck(ack) = decode_apdu(pdu).unwrap() else {
        panic!("not a SegmentACK");
    };
    assert!(ack.negative_ack && ack.sent_by_server);
    assert_eq!(
        (ack.invoke_id, ack.sequence_number, ack.actual_window_size),
        (7, 9, 4)
    );
}

#[test]
fn the_header_view_returns_what_follows_the_header_or_says_how_much_it_needs() {
    let cases: &[(&[u8], usize)] = &[
        (&[0x00, 0x05, 0x01, 0x0C, 0xAA, 0xBB], 4),
        (&[0x10, 0x08, 0xAA], 2),
        (&[0x30, 0x01, 0x0C, 0xAA], 3),
        (&[0x50, 0x01, 0x0C, 0xAA], 3),
        (&[0x60, 0x01, 0x04], 3),
        (&[0x71, 0x01, 0x04, 0xAA], 3),
    ];
    for &(apdu, header) in cases {
        let (_, parameters) = ApduHeader::decode(apdu).unwrap();
        assert_eq!(parameters, &apdu[header..], "{apdu:02x?}");
        // The header alone leaves no parameters.
        let (_, parameters) = ApduHeader::decode(&apdu[..header]).unwrap();
        assert!(parameters.is_empty(), "{apdu:02x?}");
        for len in 1..header {
            let error = ApduHeader::decode(&apdu[..len]).unwrap_err();
            assert_eq!(too_short(&error), Some((header, len)), "{apdu:02x?}");
        }
    }
    let error = ApduHeader::decode(&[]).unwrap_err();
    assert_eq!(fault(&error), Some((0, DecodingKind::InvalidEncoding)));
}

#[test]
fn a_signed_integer_is_sign_extended_from_any_width() {
    const OCTETS: [u8; 6] = [0x00, 0x01, 0x7F, 0x80, 0xFE, 0xFF];
    let mut checked = 0;
    for len in 1..=4usize {
        for pick in 0..OCTETS.len().pow(len as u32) {
            let mut contents = [0u8; 4];
            let mut rest = pick;
            for octet in &mut contents[..len] {
                *octet = OCTETS[rest % OCTETS.len()];
                rest /= OCTETS.len();
            }
            let contents = &contents[..len];
            // The expected value: the octets at the low end of four, the
            // rest filled with the sign.
            let fill = if contents[0] & 0x80 != 0 { 0xFF } else { 0x00 };
            let mut wide = [fill; 4];
            wide[4 - len..].copy_from_slice(contents);
            assert_eq!(
                primitives::decode_signed(contents).unwrap(),
                i32::from_be_bytes(wide),
                "{contents:02x?}"
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 6 + 36 + 216 + 1296);

    for contents in [&[][..], &[0x00; 5][..], &[0xFF; 8][..]] {
        let error = primitives::decode_signed(contents).unwrap_err();
        assert_eq!(fault(&error), Some((0, DecodingKind::InvalidEncoding)));
    }
}

#[test]
fn a_real_and_a_double_take_only_their_own_length() {
    assert_eq!(
        primitives::decode_real(&[0x3F, 0x80, 0x00, 0x00]).unwrap(),
        1.0
    );
    assert_eq!(
        primitives::decode_real(&[0xC2, 0xF6, 0xE9, 0x79]).unwrap(),
        -123.456
    );
    let double = 1234.5678_f64;
    assert_eq!(
        primitives::decode_double(&double.to_be_bytes()).unwrap(),
        double
    );
    for len in [0, 1, 3, 5, 7, 8, 9] {
        let error = primitives::decode_real(&vec![0x3F; len]).unwrap_err();
        assert_eq!(
            fault(&error),
            Some((0, DecodingKind::InvalidEncoding)),
            "{len}"
        );
    }
    for len in [0, 4, 7, 9, 16] {
        let error = primitives::decode_double(&vec![0x3F; len]).unwrap_err();
        assert_eq!(
            fault(&error),
            Some((0, DecodingKind::InvalidEncoding)),
            "{len}"
        );
    }
}

#[test]
fn a_context_element_is_kept_whole_or_refused_where_it_runs_out() {
    // A primitive context element and a constructed one, each kept verbatim.
    let primitive = [0x09, 0x07, 0x21, 0x01];
    assert_eq!(
        primitives::decode_application_value(&primitive, 0).unwrap(),
        (PropertyValue::ApplicationData(vec![0x09, 0x07]), 2)
    );
    let constructed = [0x21, 0x01, 0x0E, 0x21, 0x05, 0x0F, 0x21, 0x02];
    assert_eq!(
        primitives::decode_application_value(&constructed, 2).unwrap(),
        (
            PropertyValue::ApplicationData(vec![0x0E, 0x21, 0x05, 0x0F]),
            6
        )
    );

    // Contents past the end, and a frame that never closes.
    let error = primitives::decode_application_value(&[0x0A, 0x01], 0).unwrap_err();
    assert_eq!(too_short(&error), Some((3, 2)));
    let error = primitives::decode_application_value(&[0x0E, 0x21, 0x05], 0).unwrap_err();
    assert_eq!(fault(&error), Some((1, DecodingKind::Missing)));
    // An application value whose contents run out.
    let error = primitives::decode_application_value(&[0x22, 0x01], 0).unwrap_err();
    assert_eq!(too_short(&error), Some((3, 2)));

    // The validator reads Signed and CharacterString contents itself.
    let error = primitives::validate_application_value(&[0x32, 0x00], 0).unwrap_err();
    assert_eq!(too_short(&error), Some((3, 2)));
    let error = primitives::validate_application_value(&[0x75, 0x05, 0x00, 0x41], 0).unwrap_err();
    assert_eq!(too_short(&error), Some((7, 4)));
    assert_eq!(
        primitives::validate_application_value(&[0x32, 0xFF, 0x7F], 0).unwrap(),
        3
    );
    // A sign octet the value doesn't need.
    assert!(primitives::validate_application_value(&[0x32, 0x00, 0x7F], 0).is_err());
    assert!(primitives::validate_application_value(&[0x32, 0xFF, 0x80], 0).is_err());
}

#[test]
fn a_character_string_reads_its_set_and_text_or_refuses_none() {
    assert_eq!(
        primitives::decode_character_string(&[0x00, b'h', b'i']).unwrap(),
        "hi"
    );
    assert_eq!(
        primitives::decode_character_string(&[0x04, 0x00, b'h', 0x00, 0xE9]).unwrap(),
        "h\u{e9}"
    );
    assert_eq!(
        primitives::decode_character_string(&[0x05, b'h', 0xE9]).unwrap(),
        "h\u{e9}"
    );
    assert_eq!(primitives::decode_character_string(&[0x00]).unwrap(), "");
    let error = primitives::decode_character_string(&[]).unwrap_err();
    assert_eq!(fault(&error), Some((0, DecodingKind::InvalidEncoding)));
}

#[test]
fn a_timestamp_sequence_number_stops_at_sixteen_bits() {
    let largest = [0x2E, 0x1A, 0xFF, 0xFF, 0x2F];
    assert_eq!(
        primitives::decode_timestamp(&largest, 0, 2).unwrap(),
        (BACnetTimeStamp::SequenceNumber(u16::MAX), 5)
    );
    let past = [0x2E, 0x1B, 0x01, 0x00, 0x00, 0x2F];
    let error = primitives::decode_timestamp(&past, 0, 2).unwrap_err();
    assert_eq!(fault(&error), Some((2, DecodingKind::OutOfRange)));
}

#[test]
fn a_staging_buffer_reports_itself_full_instead_of_panicking() {
    assert_eq!(crate::sink::staged(&[1, 2, 3, 4], 3), Ok(&[1, 2, 3][..]));
    assert_eq!(crate::sink::staged(&[1, 2, 3, 4], 4), Ok(&[1, 2, 3, 4][..]));
    assert_eq!(
        crate::sink::staged(&[1, 2, 3, 4], 5),
        Err(SinkFull {
            needed: 5,
            available: 4
        })
    );
}
