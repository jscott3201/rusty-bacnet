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
//!   is in range, the octets cover it, and both access points are BACnet's.
//!   It agrees with the decoder: a frame decodes exactly when it gives the
//!   UI control.
//! - The receive loop's decision ([`classify_frame`], as the station the
//!   frame is addressed to) answers an XID or TEST command from a station
//!   only when that check gives its control, so a frame shorter than its
//!   length field is not answered, and a TEST echoes its information field:
//!   the octets the length field covers past the LLC header, without the
//!   padding behind them (#2851).
//! - The XID and TEST responses swap the addresses, set the response bit in
//!   the source access point, and carry the XID information or the echo.
//! - Any input of at most 1,497 octets, sent as an NPDU, decodes back.

use bacnet_transport::ethernet::{
    BACNET_LLC_DSAP, BACNET_LLC_SSAP, FrameIngress, LLC_CONTROL_TEST_CMD, LLC_CONTROL_TEST_RSP,
    LLC_CONTROL_UI, LLC_CONTROL_XID_CMD, LLC_CONTROL_XID_RSP, build_test_response,
    build_xid_response, check_llc_control, classify_frame, decode_ethernet_frame,
    encode_ethernet_frame, is_group_mac,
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
    let information = llc_length(input)
        .and_then(|length| input.get(17..14 + length))
        .filter(|_| input[14] == BACNET_LLC_DSAP && input[15] == BACNET_LLC_SSAP);
    assert_eq!(control, information.map(|_| input[16]), "{input:02x?}");
    assert_eq!(
        decoded.is_ok(),
        control == Some(LLC_CONTROL_UI),
        "{input:02x?}: the decoder and the control check disagree"
    );

    if let Some(addresses) = input.get(..12) {
        for mac in addresses.chunks(6) {
            assert_eq!(is_group_mac(mac), mac[0] & 0x01 != 0);
        }
    }

    if let Some(local) = input.first_chunk::<6>() {
        decision(input, local, control.zip(information));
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

/// The receive loop's decision on `input` at `local`, the station it is
/// addressed to, given the control octet and information field the length
/// field covers (`fields`, `None` when the control check refuses the
/// frame), and the response it sends to an XID or TEST command.
fn decision(input: &[u8], local: &[u8; 6], fields: Option<(u8, &[u8])>) {
    let decided = classify_frame(input, local);
    let Some(remote) = input
        .get(6..12)
        .map(|source| <[u8; 6]>::try_from(source).unwrap())
    else {
        assert_eq!(decided, FrameIngress::Ignore, "{input:02x?}");
        return;
    };
    let expected = if is_group_mac(&remote) {
        FrameIngress::GroupSource { source: remote }
    } else if remote == *local {
        FrameIngress::Ignore
    } else {
        match fields {
            Some((LLC_CONTROL_XID_CMD, _)) => FrameIngress::Xid { source: remote },
            Some((LLC_CONTROL_TEST_CMD, information)) => FrameIngress::Test {
                source: remote,
                data: information,
            },
            _ => FrameIngress::Decode { source: remote },
        }
    };
    assert_eq!(decided, expected, "{input:02x?}");
    match decided {
        FrameIngress::Xid { source } => responses(local, &source, None),
        FrameIngress::Test { source, data } => responses(local, &source, Some(data)),
        _ => {}
    }
}

/// The XID response, or with `echo` the TEST response, that the station at
/// `local` sends to `remote`.
fn responses(local: &[u8; 6], remote: &[u8; 6], echo: Option<&[u8]>) {
    let (response, control, info) = match echo {
        Some(echoed) => (
            build_test_response(local, remote, echoed),
            LLC_CONTROL_TEST_RSP,
            echoed,
        ),
        None => (
            build_xid_response(local, remote),
            LLC_CONTROL_XID_RSP,
            &[0x81, 0x01, 0x01][..],
        ),
    };
    let end = 17 + info.len();
    assert_eq!(response.len(), end.max(MIN_FRAME));
    assert_eq!(&response[..6], remote);
    assert_eq!(&response[6..12], local);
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
