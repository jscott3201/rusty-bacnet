//! `ethernet_llc_decode`: a BACnet frame on ISO 8802-3 (Clause 7), from any
//! octets.
//!
//! - [`decode_ethernet_frame`] takes the frame exactly when [`reference`]
//!   does: 17 octets at least; a length field of 3 to 1,500 that the
//!   octets cover; the BACnet LLC service access points and the UI control.
//!   The payload is what the length field covers past the LLC header, and
//!   anything after it (padding) is ignored.
//! - A frame it takes encodes back to the same first `14 + length` octets,
//!   padded with zeros to the 60-octet minimum, and that decodes to the
//!   same addresses and payload.
//! - [`check_llc_control`] gives the control octet exactly when the length
//!   is in range and both access points are BACnet's, which every decoded
//!   frame passes with the UI control.
//! - The XID and TEST responses to a frame carrying those commands swap the
//!   addresses, set the response bit in the source access point, and for
//!   TEST echo the octets after the LLC header, as the receive loop sends
//!   them.
//! - Any input of at most 1,497 octets, sent as an NPDU, decodes back.

use bacnet_transport::ethernet::{
    BACNET_LLC_DSAP, BACNET_LLC_SSAP, LLC_CONTROL_TEST_CMD, LLC_CONTROL_TEST_RSP, LLC_CONTROL_UI,
    LLC_CONTROL_XID_CMD, LLC_CONTROL_XID_RSP, build_test_response, build_xid_response,
    check_llc_control, decode_ethernet_frame, encode_ethernet_frame, is_group_mac,
};
use bytes::BytesMut;

/// The smallest frame on the wire, without its frame check sequence.
const MIN_FRAME: usize = 60;
/// The largest NPDU an Ethernet port carries: 1,500 octets less the LLC
/// header.
const MAX_NPDU: usize = 1497;

/// A frame as [`reference`] reads it: destination, source, payload.
pub type Frame<'a> = ([u8; 6], [u8; 6], &'a [u8]);

/// The frame in `input`, read from Clause 7's layout without the crate's
/// code, or `None` when it is not one.
pub fn reference(input: &[u8]) -> Option<Frame<'_>> {
    let length = llc_length(input)?;
    let llc = input.get(14..14 + length)?;
    (llc[..3] == [BACNET_LLC_DSAP, BACNET_LLC_SSAP, LLC_CONTROL_UI]).then(|| {
        (
            input[..6].try_into().unwrap(),
            input[6..12].try_into().unwrap(),
            &llc[3..],
        )
    })
}

/// The length field of a frame of 17 octets or more, when it is 3 to 1,500.
fn llc_length(input: &[u8]) -> Option<usize> {
    if input.len() < 17 {
        return None;
    }
    let length = usize::from(u16::from_be_bytes([input[12], input[13]]));
    (3..=1500).contains(&length).then_some(length)
}

fn encoded(destination: &[u8; 6], source: &[u8; 6], npdu: &[u8]) -> Vec<u8> {
    let mut wire = BytesMut::new();
    encode_ethernet_frame(&mut wire, destination, source, npdu);
    wire.to_vec()
}

/// Runs every check on `input`.
pub fn check(input: &[u8]) {
    let decoded = decode_ethernet_frame(input);
    match (&decoded, reference(input)) {
        (Ok(frame), Some((destination, source, payload))) => {
            assert_eq!(frame.destination, destination);
            assert_eq!(frame.source, source);
            assert_eq!(&frame.payload[..], payload);
            round_trip(input, &destination, &source, payload);
        }
        (Err(_), None) => {}
        (decoded, expected) => panic!("{input:02x?}: decoded {decoded:?}, expected {expected:?}"),
    }

    let control = check_llc_control(input);
    let expected = llc_length(input)
        .filter(|_| input[14] == BACNET_LLC_DSAP && input[15] == BACNET_LLC_SSAP)
        .map(|_| input[16]);
    assert_eq!(control, expected, "{input:02x?}");
    if decoded.is_ok() {
        assert_eq!(control, Some(LLC_CONTROL_UI));
    }

    if let Some(addresses) = input.get(..12) {
        for mac in addresses.chunks(6) {
            assert_eq!(is_group_mac(mac), mac[0] & 0x01 != 0);
        }
    }

    if control == Some(LLC_CONTROL_XID_CMD) || control == Some(LLC_CONTROL_TEST_CMD) {
        responses(input, control == Some(LLC_CONTROL_TEST_CMD));
    }

    if input.len() <= MAX_NPDU {
        let local = [0x02, 0x00, 0x5E, 0x10, 0x20, 0x30];
        let peer = [0x02, 0x00, 0x5E, 0x40, 0x50, 0x60];
        let wire = encoded(&peer, &local, input);
        let frame = decode_ethernet_frame(&wire).expect("an encoded NPDU decodes");
        assert_eq!((frame.destination, frame.source), (peer, local));
        assert_eq!(&frame.payload[..], input);
    }
}

fn round_trip(input: &[u8], destination: &[u8; 6], source: &[u8; 6], payload: &[u8]) {
    let end = 17 + payload.len();
    let wire = encoded(destination, source, payload);
    assert_eq!(wire.len(), end.max(MIN_FRAME));
    assert_eq!(
        &wire[..end],
        &input[..end],
        "a frame re-encoded to other octets"
    );
    assert!(
        wire[end..].iter().all(|&octet| octet == 0),
        "padding not zero"
    );
    let again = decode_ethernet_frame(&wire).expect("an encoded frame decodes");
    assert_eq!(again.destination, *destination);
    assert_eq!(again.source, *source);
    assert_eq!(&again.payload[..], payload);
}

/// The XID or TEST response the receive loop sends to the frame in `input`,
/// as from the station it was sent to.
fn responses(input: &[u8], test: bool) {
    let local: [u8; 6] = input[..6].try_into().unwrap();
    let remote: [u8; 6] = input[6..12].try_into().unwrap();
    let (response, control, info) = if test {
        let echoed = &input[17..];
        (
            build_test_response(&local, &remote, echoed),
            LLC_CONTROL_TEST_RSP,
            echoed,
        )
    } else {
        (
            build_xid_response(&local, &remote),
            LLC_CONTROL_XID_RSP,
            &[0x81, 0x01, 0x01][..],
        )
    };
    let end = 17 + info.len();
    assert_eq!(response.len(), end.max(MIN_FRAME));
    assert_eq!(&response[..6], &remote);
    assert_eq!(&response[6..12], &local);
    assert_eq!(
        usize::from(u16::from_be_bytes([response[12], response[13]])),
        info.len() + 3
    );
    assert_eq!(
        response[14..17],
        [BACNET_LLC_DSAP, BACNET_LLC_SSAP | 0x01, control]
    );
    assert_eq!(&response[17..end], info);
    assert!(response[end..].iter().all(|&octet| octet == 0));
    // A response is not a BACnet UI frame: neither check takes it.
    assert_eq!(check_llc_control(&response), None);
    assert!(decode_ethernet_frame(&response).is_err());
}
