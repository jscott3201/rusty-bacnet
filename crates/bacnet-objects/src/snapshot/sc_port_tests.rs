//! The BACnet/SC port snapshot format (#2852): what it keeps, the octets it
//! writes, and each refusal with the kind it names.

use bacnet_types::enums::ObjectType;
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::sc_port::MAX_CERTIFICATE_PEM_OCTETS;

use super::{MAGIC, MAX_LEN, decode, encode};
use crate::network_port::{ScPortOrigin, ScPortSnapshot};
use crate::snapshot::PersistenceErrorKind as Kind;

fn port() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::NETWORK_PORT, 3).unwrap()
}

fn snapshot() -> ScPortSnapshot {
    ScPortSnapshot {
        certificates_origin: ScPortOrigin::Changed,
        operational_certificate: b"operational".to_vec(),
        issuer_certificates: [b"issuer one".to_vec(), Vec::new()],
        settings_origin: ScPortOrigin::Configured,
        direct_initiate: true,
        direct_accept: false,
    }
}

/// `octets` with their last four replaced by the checksum of the rest, as
/// a file a later build wrote would carry.
fn resealed(mut octets: Vec<u8>) -> Vec<u8> {
    let body = octets.len() - 4;
    let checksum = crate::durable::crc32(&octets[..body]);
    octets[body..].copy_from_slice(&checksum.to_be_bytes());
    octets
}

#[test]
fn a_snapshot_round_trips_with_each_setting_and_slot() {
    for (direct_initiate, direct_accept) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        for issuers in [
            [Vec::new(), Vec::new()],
            [b"one".to_vec(), Vec::new()],
            [Vec::new(), b"two".to_vec()],
            [b"one".to_vec(), b"two".to_vec()],
        ] {
            for (certificates_origin, settings_origin) in [
                (ScPortOrigin::Configured, ScPortOrigin::Configured),
                (ScPortOrigin::Configured, ScPortOrigin::Changed),
                (ScPortOrigin::Changed, ScPortOrigin::Configured),
                (ScPortOrigin::Changed, ScPortOrigin::Changed),
            ] {
                let saved = ScPortSnapshot {
                    certificates_origin,
                    issuer_certificates: issuers.clone(),
                    settings_origin,
                    direct_initiate,
                    direct_accept,
                    ..snapshot()
                };
                let octets = encode(port(), &saved).unwrap();
                assert_eq!(decode(port(), &octets).unwrap(), saved);
            }
        }
    }
}

#[test]
fn the_octets_are_the_documented_ones() {
    let octets = encode(port(), &snapshot()).unwrap();
    let mut expected = Vec::new();
    expected.extend_from_slice(b"RBNSCP01");
    expected.extend_from_slice(&port().encode());
    // Direct initiate on and accept off, the configuration's, with the
    // certificates of an activation.
    expected.push(0b101);
    expected.extend_from_slice(&11u32.to_be_bytes());
    expected.extend_from_slice(b"operational");
    expected.extend_from_slice(&10u32.to_be_bytes());
    expected.extend_from_slice(b"issuer one");
    expected.extend_from_slice(&0u32.to_be_bytes());
    let checksum = crate::durable::crc32(&expected);
    expected.extend_from_slice(&checksum.to_be_bytes());
    assert_eq!(octets, expected);
    assert_eq!(MAGIC, *b"RBNSCP01");

    let mut configured = snapshot();
    configured.certificates_origin = ScPortOrigin::Configured;
    assert_eq!(encode(port(), &configured).unwrap()[12], 0b0001);
    configured.settings_origin = ScPortOrigin::Changed;
    assert_eq!(encode(port(), &configured).unwrap()[12], 0b1001);
}

#[test]
fn certificates_of_the_largest_size_fit_and_one_octet_more_is_refused() {
    let full = vec![b'A'; MAX_CERTIFICATE_PEM_OCTETS];
    let largest = ScPortSnapshot {
        operational_certificate: full.clone(),
        issuer_certificates: [full.clone(), full.clone()],
        ..snapshot()
    };
    let octets = encode(port(), &largest).unwrap();
    assert_eq!(octets.len(), MAX_LEN);
    assert_eq!(decode(port(), &octets).unwrap(), largest);

    let mut over = full;
    over.push(b'A');
    for slot in 0..3 {
        let mut refused = snapshot();
        match slot {
            0 => refused.operational_certificate = over.clone(),
            slot => refused.issuer_certificates[slot - 1] = over.clone(),
        }
        let error = encode(port(), &refused).unwrap_err();
        assert_eq!(error.kind(), Kind::RefusedOnEncode, "slot {slot}");
    }
}

#[test]
fn a_later_version_is_named_and_another_format_or_object_refused() {
    let octets = encode(port(), &snapshot()).unwrap();

    let mut later = octets.clone();
    later[..8].copy_from_slice(b"RBNSCP02");
    // Whatever a later version's checksum covers, it is named as one.
    assert_eq!(
        decode(port(), &later).unwrap_err().kind(),
        Kind::UnknownVersion(2)
    );
    assert_eq!(
        decode(port(), &resealed(later)).unwrap_err().kind(),
        Kind::UnknownVersion(2)
    );

    let mut other = octets.clone();
    other[..8].copy_from_slice(b"RBNNCL01");
    assert_eq!(
        decode(port(), &other).unwrap_err().kind(),
        Kind::NotThisFormat
    );
    assert_eq!(decode(port(), &[]).unwrap_err().kind(), Kind::NotThisFormat);

    let elsewhere = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 4).unwrap();
    assert_eq!(
        decode(elsewhere, &octets).unwrap_err().kind(),
        Kind::OtherObject
    );

    let mut long = octets;
    long.resize(MAX_LEN + 1, 0);
    assert_eq!(decode(port(), &long).unwrap_err().kind(), Kind::TooLarge);
}

#[test]
fn a_changed_octet_anywhere_fails_the_checksum() {
    let octets = encode(port(), &snapshot()).unwrap();
    // Past the header, whose faults have kinds of their own.
    for index in 12..octets.len() {
        let mut damaged = octets.clone();
        damaged[index] ^= 0x01;
        let error = decode(port(), &damaged).unwrap_err();
        assert_eq!(error.kind(), Kind::Damaged, "octet {index}");
    }
}

#[test]
fn a_file_cut_short_is_refused_at_every_length() {
    let octets = encode(port(), &snapshot()).unwrap();
    for length in 0..octets.len() {
        let error = decode(port(), &octets[..length]).unwrap_err();
        assert!(
            matches!(
                error.kind(),
                Kind::Truncated | Kind::Damaged | Kind::NotThisFormat
            ),
            "length {length}: {error}"
        );
    }
}

#[test]
fn values_no_save_writes_are_refused_under_a_sound_checksum() {
    let octets = encode(port(), &snapshot()).unwrap();
    let flags = 12;

    for bit in 4..8 {
        let mut unknown_flag = octets.clone();
        unknown_flag[flags] |= 1 << bit;
        let error = decode(port(), &resealed(unknown_flag)).unwrap_err();
        assert_eq!(error.kind(), Kind::Damaged);
        assert!(
            error.to_string().contains("settings no save writes"),
            "{error}"
        );
    }

    // The operational certificate's length, set past the cap.
    let mut too_large = octets.clone();
    too_large[flags + 1..flags + 5]
        .copy_from_slice(&(MAX_CERTIFICATE_PEM_OCTETS as u32 + 1).to_be_bytes());
    let error = decode(port(), &resealed(too_large)).unwrap_err();
    assert_eq!(error.kind(), Kind::Damaged);
    assert!(
        error.to_string().contains("certificate too large"),
        "{error}"
    );

    // A length that runs past the end.
    let mut past_the_end = octets.clone();
    past_the_end[flags + 1..flags + 5].copy_from_slice(&1000u32.to_be_bytes());
    let error = decode(port(), &resealed(past_the_end)).unwrap_err();
    assert_eq!(error.kind(), Kind::Truncated);

    // Octets after the last certificate.
    let mut trailing = octets[..octets.len() - 4].to_vec();
    trailing.extend_from_slice(&[0; 5]);
    let error = decode(port(), &resealed(trailing)).unwrap_err();
    assert_eq!(error.kind(), Kind::Damaged);
    assert!(
        error.to_string().contains("after its last certificate"),
        "{error}"
    );

    // No certificates at all after the flags.
    let bare = octets[..flags + 1 + 4].to_vec();
    let error = decode(port(), &resealed(bare)).unwrap_err();
    assert_eq!(error.kind(), Kind::Truncated);
}
