//! The frame decode (`bacnet-ops-core`) words a B/IP or B/IPv6 link
//! refusal, and a B/IPv6 VMAC, without the transport, which it can't depend
//! on. These hold its wording to the transport's own, over every refusal
//! the two codecs' decoders can give.

use std::collections::BTreeSet;

use bacnet_transport::bip6::{Bip6Vmac, decode_bvll6, format_vmac_text};
use bacnet_transport::bvll::decode_bvll;

use crate::decode::frame::{Framing, summarize_frame};

/// Datagrams of BVLC type `kind` with every function from 0 to `functions`
/// and one far past them, each with every payload length up to `longest`,
/// and the header faults: too short, another type, a Length that is wrong.
fn datagrams(kind: u8, functions: u8, longest: usize) -> Vec<Vec<u8>> {
    let mut all: Vec<Vec<u8>> = vec![
        vec![],
        vec![kind],
        vec![kind, 0x0A, 0x00],
        vec![kind ^ 0x03, 0x0A, 0x00, 0x04],
        vec![kind, 0x0A, 0x00, 0x09, 1, 2],
        vec![kind, 0x0A, 0x00, 0x04, 1, 2],
    ];
    for function in (0..=functions).chain([0x7F, 0xFF]) {
        for length in 0..=longest {
            let total = u16::try_from(4 + length).unwrap().to_be_bytes();
            let mut datagram = vec![kind, function, total[0], total[1]];
            datagram.extend((0..length).map(|octet| octet as u8));
            all.push(datagram);
        }
    }
    all
}

/// The offset in `decoding error at offset N: ...`.
fn offset(text: &str) -> Option<String> {
    let rest = text.strip_prefix("malformed: decoding error at offset ")?;
    Some(rest.split(':').next()?.to_string())
}

#[test]
fn a_bip_refusal_reads_as_the_transport_words_it() {
    let mut offsets = BTreeSet::new();
    let mut refused = 0;
    for datagram in datagrams(0x81, 0x0D, 24) {
        let theirs = decode_bvll(&datagram)
            .and_then(|message| message.message().map(|_| ()))
            .err()
            .map(|error| format!("malformed: {error}"));
        let ours = summarize_frame(Framing::Bip, &datagram);
        // A good link over a bad NPDU is a parse error too, but not the
        // link's: only refusals of the link are compared.
        if theirs.is_some() {
            assert_eq!(ours.parse_error, theirs, "{datagram:02X?}");
            assert_eq!(ours.problem, theirs, "{datagram:02X?}");
            offsets.extend(offset(theirs.as_deref().unwrap()));
            refused += 1;
        } else {
            let text = ours.parse_error.unwrap_or_default();
            assert!(!text.contains("BVL"), "{datagram:02X?}: {text}");
        }
    }
    assert!(refused > 100, "{refused}");
    assert_eq!(
        offsets.into_iter().collect::<Vec<_>>(),
        ["0", "1", "2", "4"],
        "every field a refusal can name was refused"
    );
}

#[test]
fn a_bip6_refusal_reads_as_the_transport_words_it() {
    let mut offsets = BTreeSet::new();
    let mut refused = 0;
    for datagram in datagrams(0x82, 0x0D, 40) {
        let theirs = decode_bvll6(&datagram)
            .err()
            .map(|error| format!("malformed: {error}"));
        let ours = summarize_frame(Framing::Bip6, &datagram);
        if theirs.is_some() {
            assert_eq!(ours.parse_error, theirs, "{datagram:02X?}");
            assert_eq!(ours.problem, theirs, "{datagram:02X?}");
            offsets.extend(offset(theirs.as_deref().unwrap()));
            refused += 1;
        } else {
            let text = ours.parse_error.unwrap_or_default();
            assert!(!text.contains("BVL"), "{datagram:02X?}: {text}");
        }
    }
    assert!(refused > 100, "{refused}");
    assert_eq!(
        offsets.into_iter().collect::<Vec<_>>(),
        ["0", "1", "2", "4"],
        "every field a refusal can name was refused"
    );
}

/// The source and destination VMACs of a B/IPv6 frame are written as the
/// transport writes one, which the target grammar reads back.
#[test]
fn a_bip6_vmac_reads_as_the_transport_writes_it() {
    for vmac in [[0, 0, 0], [0x00, 0x04, 0xD2], [0xAB, 0xCD, 0xEF], [0xFF; 3]] {
        let text = Some(format_vmac_text(Bip6Vmac::new(vmac)));
        // An Original-Broadcast-NPDU (0x02) from `vmac` with a one-octet NPDU.
        let datagram = [0x82, 0x02, 0x00, 0x08, vmac[0], vmac[1], vmac[2], 0x01];
        let summary = summarize_frame(Framing::Bip6, &datagram);
        assert_eq!(summary.link_source, text);
        assert_eq!(summary.link_destination, None);
        // An Original-Unicast-NPDU (0x01) from 0x000102 to `vmac`.
        let datagram = [
            0x82, 0x01, 0x00, 0x0B, 0x00, 0x01, 0x02, vmac[0], vmac[1], vmac[2], 0x01,
        ];
        let summary = summarize_frame(Framing::Bip6, &datagram);
        assert_eq!(
            summary.link_source,
            Some(format_vmac_text(Bip6Vmac::new([0, 1, 2])))
        );
        assert_eq!(summary.link_destination, text);
    }
}
