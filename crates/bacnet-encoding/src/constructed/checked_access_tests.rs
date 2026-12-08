//! Malformed input at the constructed-type sites that once indexed their
//! data (#2916): the refusals are the ones given before, and the reworked
//! integer and address readers give the same values.

use core::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

use bacnet_types::constructed::BACnetEventParameter;
use bacnet_types::error::{DecodingKind, Error};
use bytes::BytesMut;

use super::log_fields::{decode_integer, encode_ctx_integer};
use super::{decode_event_parameter, decode_fdt_entry, encode_fdt_entry};

fn too_short(error: &Error) -> Option<(usize, usize)> {
    match *error {
        Error::BufferTooShort { need, have } => Some((need, have)),
        _ => None,
    }
}

#[test]
fn a_log_integer_keeps_its_value_in_the_fewest_octets() {
    let cases: &[(i64, usize)] = &[
        (0, 1),
        (1, 1),
        (-1, 1),
        (127, 1),
        (-128, 1),
        (128, 2),
        (-129, 2),
        (0x7FFF, 2),
        (-0x8000, 2),
        (0x8000, 3),
        (-0x8001, 3),
        (i64::from(i32::MAX), 4),
        (i64::from(i32::MIN), 4),
        (1 << 40, 6),
        (-(1 << 40), 6),
        (i64::MAX, 8),
        (i64::MIN, 8),
        (i64::MIN + 1, 8),
        (-(1 << 55), 7),
        ((1 << 55) - 1, 7),
        (1 << 55, 8),
    ];
    for &(value, octets) in cases {
        let mut buf = BytesMut::new();
        encode_ctx_integer(&mut buf, 3, value);
        // Context tag 3 with the contents' length, in a second octet past
        // four.
        let header: &[u8] = if octets <= 4 {
            &[0x38 | octets as u8]
        } else {
            &[0x3D, octets as u8]
        };
        let contents = buf.strip_prefix(header).expect("the header");
        assert_eq!(contents.len(), octets, "{value}");
        assert_eq!(decode_integer(contents, 0).unwrap(), value);
    }
    // Sign octets a sender didn't need to send are still read.
    assert_eq!(decode_integer(&[0xFF, 0xFF, 0x80], 0).unwrap(), -128);
    assert_eq!(decode_integer(&[0x00, 0x00, 0x80], 0).unwrap(), 128);
}

#[test]
fn a_log_integer_of_no_octets_or_more_than_eight_is_refused() {
    for len in [0, 9, 16] {
        let contents = vec![0xFF; len];
        let error = decode_integer(&contents, 7).unwrap_err();
        assert_eq!(
            error.decode_fault(),
            Some((7, DecodingKind::InvalidEncoding)),
            "{len} octets"
        );
    }
}

#[test]
fn a_foreign_device_address_is_six_or_eighteen_octets() {
    let v4 = [
        0x0D, 0x06, 192, 168, 1, 2, 0xBA, 0xC0, 0x19, 0x3C, 0x29, 0x1E,
    ];
    let (entry, end) = decode_fdt_entry(&v4, 0).unwrap();
    assert_eq!(end, v4.len());
    assert_eq!(
        entry.address,
        SocketAddr::from((Ipv4Addr::new(192, 168, 1, 2), 0xBAC0))
    );
    assert_eq!((entry.time_to_live, entry.remaining_time_to_live), (60, 30));
    let mut again = BytesMut::new();
    encode_fdt_entry(&mut again, &entry);
    assert_eq!(&again[..], v4);

    let ip: [u8; 16] = core::array::from_fn(|at| 0xA0 + at as u8);
    let mut v6 = vec![0x0D, 0x12];
    v6.extend_from_slice(&ip);
    v6.extend_from_slice(&[0xBA, 0xC1, 0x19, 0x3C, 0x29, 0x1E]);
    let (entry, end) = decode_fdt_entry(&v6, 0).unwrap();
    assert_eq!(end, v6.len());
    assert_eq!(
        entry.address,
        SocketAddr::from((Ipv6Addr::from(ip), 0xBAC1))
    );
    let mut again = BytesMut::new();
    encode_fdt_entry(&mut again, &entry);
    assert_eq!(&again[..], v6);

    // Any other length is refused, whichever pattern it comes nearest.
    for len in [0usize, 1, 5, 7, 16, 17, 19] {
        let mut other = vec![0x0D, len as u8];
        if len < 5 {
            other[0] = 0x08 | len as u8;
            other.truncate(1);
        }
        other.extend(core::iter::repeat_n(0x11, len));
        other.extend_from_slice(&[0x19, 0x3C, 0x29, 0x1E]);
        let error = decode_fdt_entry(&other, 0).unwrap_err();
        assert_eq!(
            error.decode_fault(),
            Some((0, DecodingKind::InvalidEncoding)),
            "{len} octets"
        );
    }
    // An address cut short is the data running out.
    let error = decode_fdt_entry(&v4[..6], 0).unwrap_err();
    assert_eq!(too_short(&error), Some((8, 6)));
}

#[test]
fn the_legacy_event_parameter_wrapper_needs_its_closing_pair() {
    // The opening pair alone, and with one octet after it.
    let error = decode_event_parameter(&[0xFE, 0xFF], 0).unwrap_err();
    assert_eq!(too_short(&error), Some((4, 2)));
    let error = decode_event_parameter(&[0xFE, 0xFF, 0xFF], 0).unwrap_err();
    assert_eq!(too_short(&error), Some((4, 3)));
    // Behind other octets, the count is still from the start of the data.
    let error = decode_event_parameter(&[0x00, 0xFE, 0xFF, 0xFF], 1).unwrap_err();
    assert_eq!(too_short(&error), Some((5, 4)));

    let error = decode_event_parameter(&[0xFE, 0xFF, 0x01, 0x02], 0).unwrap_err();
    assert_eq!(
        error.decode_fault(),
        Some((0, DecodingKind::InvalidEncoding))
    );

    let opaque = |data: &[u8]| BACnetEventParameter::Opaque {
        tag: u8::MAX,
        data: data.to_vec(),
    };
    assert_eq!(
        decode_event_parameter(&[0xFE, 0xFF, 0xFF, 0xFF], 0).unwrap(),
        (opaque(&[]), 4)
    );
    assert_eq!(
        decode_event_parameter(&[0xFE, 0xFF, 0xAA, 0xFF, 0xFF], 0).unwrap(),
        (opaque(&[0xAA]), 5)
    );
}
