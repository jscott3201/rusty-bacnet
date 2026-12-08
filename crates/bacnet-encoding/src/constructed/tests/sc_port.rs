//! BACnet/SC port status values (#2852): golden vectors built by hand from
//! the Addendum 135-2020cc productions, and refusal of malformed values.

use super::*;
use bacnet_types::constructed::{
    BACnetHealth, BACnetHostAddress, BACnetHostNPort, BACnetSCDirectConnection,
    BACnetSCFailedConnectionRequest, BACnetSCHubConnection, BACnetSCHubFunctionConnection,
    UNSPECIFIED_DATE_TIME,
};
use bacnet_types::enums::{ErrorClass, ErrorCode, PropertyIdentifier, ScConnectionState};
use bacnet_types::primitives::{Date, Time};
use std::net::{IpAddr, Ipv4Addr};

/// 2026-12-07, a Monday, at 13:59:41.00.
const WHEN: (Date, Time) = (
    Date {
        year: 126,
        month: 12,
        day: 7,
        day_of_week: 1,
    },
    Time {
        hour: 13,
        minute: 59,
        second: 41,
        hundredths: 0,
    },
);
/// [`WHEN`] as an application Date then an application Time.
const WHEN_OCTETS: [u8; 10] = [0xA4, 126, 12, 7, 1, 0xB4, 13, 59, 41, 0];
/// The unspecified date and time, the same way.
const NEVER_OCTETS: [u8; 10] = [0xA4, 255, 255, 255, 255, 0xB4, 255, 255, 255, 255];
/// 10.0.0.9 port 47808 as a bare BACnetHostNPort.
const PEER_OCTETS: [u8; 10] = [0x0E, 0x1C, 10, 0, 0, 9, 0x0F, 0x1A, 0xBA, 0xC0];
const VMAC: [u8; 6] = [2, 0x11, 0x22, 0x33, 0x44, 0x55];
const UUID: [u8; 16] = [
    0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E, 0x1F,
];
/// COMMUNICATION (7) and WEBSOCKET_CLOSED_ABNORMALLY (173), each an
/// application ENUMERATED of one octet.
const LOST_OCTETS: [u8; 4] = [0x91, 7, 0x91, 173];
const LOST: (ErrorClass, ErrorCode) = (
    ErrorClass::COMMUNICATION,
    ErrorCode::WEBSOCKET_CLOSED_ABNORMALLY,
);

fn peer() -> BACnetHostNPort {
    BACnetHostNPort {
        host: BACnetHostAddress::Ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 9))),
        port: 0xBAC0,
    }
}

/// `body` between an opening and a closing context tag `tag` (below 15).
fn framed(tag: u8, body: &[u8]) -> Vec<u8> {
    [&[(tag << 4) | 0x0E][..], body, &[(tag << 4) | 0x0F]].concat()
}

/// "lost" as a CharacterString under context tag `tag`: an extended length
/// of 5, the UTF-8 character set octet, then the text.
fn lost_text(tag: u8) -> Vec<u8> {
    [&[(tag << 4) | 0x0D, 5, 0][..], b"lost"].concat()
}

fn octets(tag: u8, value: &[u8]) -> Vec<u8> {
    [&[(tag << 4) | 0x0D, value.len() as u8][..], value].concat()
}

/// Every proper prefix of `bytes` fails to decode, or decodes to less than
/// the whole: none panics.
fn prefixes_never_panic<T>(
    bytes: &[u8],
    decode: impl Fn(&[u8], usize) -> Result<(T, usize), Error>,
) {
    for end in 0..bytes.len() {
        if let Ok((_, used)) = decode(&bytes[..end], 0) {
            assert!(used <= end);
        }
    }
}

#[test]
fn a_hub_connection_is_a_state_two_times_and_an_optional_error() {
    let connected = BACnetSCHubConnection {
        connection_state: ScConnectionState::CONNECTED,
        connect_timestamp: WHEN,
        disconnect_timestamp: UNSPECIFIED_DATE_TIME,
        error: None,
        error_details: None,
    };
    let connected_octets = [
        &[0x09, 1][..], // connection-state [0]
        &framed(1, &WHEN_OCTETS),
        &framed(2, &NEVER_OCTETS),
    ]
    .concat();
    let dropped = BACnetSCHubConnection {
        connection_state: ScConnectionState::DISCONNECTED_WITH_ERRORS,
        connect_timestamp: WHEN,
        disconnect_timestamp: WHEN,
        error: Some(LOST),
        error_details: Some("lost".into()),
    };
    let dropped_octets = [
        &[0x09, 2][..],
        &framed(1, &WHEN_OCTETS),
        &framed(2, &WHEN_OCTETS),
        &framed(3, &LOST_OCTETS),
        &lost_text(4),
    ]
    .concat();
    // An error with no details, and a code that needs two octets (256).
    let wide = BACnetSCHubConnection {
        connection_state: ScConnectionState::FAILED_TO_CONNECT,
        error: Some((ErrorClass::COMMUNICATION, ErrorCode::from_raw(256))),
        error_details: None,
        ..dropped.clone()
    };
    let wide_octets = [
        &[0x09, 3][..],
        &framed(1, &WHEN_OCTETS),
        &framed(2, &WHEN_OCTETS),
        &framed(3, &[0x91, 7, 0x92, 1, 0]),
    ]
    .concat();
    for (bytes, value) in [
        (&connected_octets, &connected),
        (&dropped_octets, &dropped),
        (&wide_octets, &wide),
    ] {
        let mut buf = BytesMut::new();
        encode_sc_hub_connection(&mut buf, value).unwrap();
        assert_eq!(&buf[..], &bytes[..], "{value:?}");
        assert_eq!(
            decode_sc_hub_connection(bytes, 0).unwrap(),
            (value.clone(), bytes.len())
        );
        prefixes_never_panic(bytes, decode_sc_hub_connection);
    }
    // The never-connected value is 26 octets.
    let mut buf = BytesMut::new();
    encode_sc_hub_connection(&mut buf, &BACnetSCHubConnection::NEVER).unwrap();
    assert_eq!(
        &buf[..],
        [
            &[0x09, 0][..],
            &framed(1, &NEVER_OCTETS),
            &framed(2, &NEVER_OCTETS)
        ]
        .concat()
    );
}

#[test]
fn a_hub_connection_refuses_malformed_members() {
    let good = [
        &[0x09, 2][..],
        &framed(1, &WHEN_OCTETS),
        &framed(2, &WHEN_OCTETS),
        &framed(3, &LOST_OCTETS),
        &lost_text(4),
    ]
    .concat();
    assert!(decode_sc_hub_connection(&good, 0).is_ok());
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty", vec![]),
        // The state under context tag 1.
        ("misplaced state", [&[0x19, 2][..], &good[2..]].concat()),
        // The state as an application ENUMERATED.
        ("application state", [&[0x91, 2][..], &good[2..]].concat()),
        // The connect time left out.
        (
            "no connect time",
            [&[0x09, 2][..], &framed(2, &WHEN_OCTETS)].concat(),
        ),
        // A Date of three octets.
        (
            "short date",
            [
                &[0x09, 2][..],
                &framed(1, &[0xA3, 126, 12, 7, 0xB4, 13, 59, 41, 0]),
                &framed(2, &WHEN_OCTETS),
            ]
            .concat(),
        ),
        // The Time before the Date.
        (
            "time first",
            [
                &[0x09, 2][..],
                &framed(1, &[0xB4, 13, 59, 41, 0, 0xA4, 126, 12, 7, 1]),
                &framed(2, &WHEN_OCTETS),
            ]
            .concat(),
        ),
        // The disconnect time never closes.
        (
            "unclosed time",
            [
                &[0x09, 2][..],
                &framed(1, &WHEN_OCTETS),
                &[0x2E],
                &WHEN_OCTETS,
            ]
            .concat(),
        ),
        // An error of one ENUMERATED.
        (
            "half an error",
            [
                &[0x09, 2][..],
                &framed(1, &WHEN_OCTETS),
                &framed(2, &WHEN_OCTETS),
                &framed(3, &[0x91, 7]),
            ]
            .concat(),
        ),
        // An error class past 16 bits.
        (
            "wide class",
            [
                &[0x09, 2][..],
                &framed(1, &WHEN_OCTETS),
                &framed(2, &WHEN_OCTETS),
                &framed(3, &[0x93, 1, 0, 0, 0x91, 173]),
            ]
            .concat(),
        ),
        // An error of Unsigned values.
        (
            "unsigned error",
            [
                &[0x09, 2][..],
                &framed(1, &WHEN_OCTETS),
                &framed(2, &WHEN_OCTETS),
                &framed(3, &[0x21, 7, 0x21, 173]),
            ]
            .concat(),
        ),
        // Details whose length runs past the data.
        (
            "truncated details",
            [
                &[0x09, 2][..],
                &framed(1, &WHEN_OCTETS),
                &framed(2, &WHEN_OCTETS),
                &[0x4D, 9, 0, b'l'],
            ]
            .concat(),
        ),
        // Details that are not UTF-8.
        (
            "bad text",
            [
                &[0x09, 2][..],
                &framed(1, &WHEN_OCTETS),
                &framed(2, &WHEN_OCTETS),
                &[0x4B, 0, 0xFF, 0xFE],
            ]
            .concat(),
        ),
    ];
    for (name, bytes) in cases {
        assert!(decode_sc_hub_connection(&bytes, 0).is_err(), "{name}");
    }
}

fn function_connection() -> (BACnetSCHubFunctionConnection, Vec<u8>) {
    let value = BACnetSCHubFunctionConnection {
        connection_state: ScConnectionState::DISCONNECTED_WITH_ERRORS,
        connect_timestamp: WHEN,
        disconnect_timestamp: WHEN,
        peer_address: peer(),
        peer_vmac: VMAC,
        peer_uuid: UUID,
        error: Some(LOST),
        error_details: Some("lost".into()),
    };
    let bytes = [
        &[0x09, 2][..],
        &framed(1, &WHEN_OCTETS),
        &framed(2, &WHEN_OCTETS),
        &framed(3, &PEER_OCTETS),
        &octets(4, &VMAC),
        &octets(5, &UUID),
        &framed(6, &LOST_OCTETS),
        &lost_text(7),
    ]
    .concat();
    (value, bytes)
}

#[test]
fn a_hub_function_connection_names_its_peer() {
    let (dropped, dropped_octets) = function_connection();
    let connected = BACnetSCHubFunctionConnection {
        connection_state: ScConnectionState::CONNECTED,
        disconnect_timestamp: UNSPECIFIED_DATE_TIME,
        error: None,
        error_details: None,
        ..dropped.clone()
    };
    let connected_octets = [
        &[0x09, 1][..],
        &framed(1, &WHEN_OCTETS),
        &framed(2, &NEVER_OCTETS),
        &framed(3, &PEER_OCTETS),
        &octets(4, &VMAC),
        &octets(5, &UUID),
    ]
    .concat();
    for (bytes, value) in [(&dropped_octets, &dropped), (&connected_octets, &connected)] {
        let mut buf = BytesMut::new();
        encode_sc_hub_function_connection(&mut buf, value).unwrap();
        assert_eq!(&buf[..], &bytes[..], "{value:?}");
        assert_eq!(
            decode_sc_hub_function_connection(bytes, 0).unwrap(),
            (value.clone(), bytes.len())
        );
        prefixes_never_panic(bytes, decode_sc_hub_function_connection);
    }
    // In a list, a record without an error is followed by the next one's
    // state, which is not taken for an error.
    let list = [connected_octets.clone(), dropped_octets.clone()].concat();
    assert_eq!(
        decode_sc_hub_function_connection_list(&list).unwrap(),
        vec![connected, dropped]
    );
}

#[test]
fn a_hub_function_connection_refuses_malformed_members() {
    let head = [
        &[0x09, 1][..],
        &framed(1, &WHEN_OCTETS),
        &framed(2, &NEVER_OCTETS),
    ]
    .concat();
    let cases: Vec<(&str, Vec<u8>)> = vec![
        // The address left out: required here.
        (
            "no address",
            [&head[..], &octets(4, &VMAC), &octets(5, &UUID)].concat(),
        ),
        // A VMAC of five and of seven octets.
        (
            "short vmac",
            [
                &head[..],
                &framed(3, &PEER_OCTETS),
                &[0x4D, 5, 1, 2, 3, 4, 5],
                &octets(5, &UUID),
            ]
            .concat(),
        ),
        (
            "long vmac",
            [
                &head[..],
                &framed(3, &PEER_OCTETS),
                &octets(4, &[0; 7]),
                &octets(5, &UUID),
            ]
            .concat(),
        ),
        // A UUID of fifteen octets.
        (
            "short uuid",
            [
                &head[..],
                &framed(3, &PEER_OCTETS),
                &octets(4, &VMAC),
                &octets(5, &UUID[..15]),
            ]
            .concat(),
        ),
        // The UUID left out.
        (
            "no uuid",
            [&head[..], &framed(3, &PEER_OCTETS), &octets(4, &VMAC)].concat(),
        ),
        // An address whose port is past 16 bits.
        (
            "wide port",
            [
                &head[..],
                &framed(3, &[0x0E, 0x1C, 10, 0, 0, 9, 0x0F, 0x1B, 1, 0, 0]),
                &octets(4, &VMAC),
                &octets(5, &UUID),
            ]
            .concat(),
        ),
    ];
    for (name, bytes) in cases {
        assert!(
            decode_sc_hub_function_connection(&bytes, 0).is_err(),
            "{name}"
        );
    }
}

/// "wss://n.example:4443" as a CharacterString under context tag 0.
const URI: &str = "wss://n.example:4443";

fn uri_octets(uri: &str) -> Vec<u8> {
    [&[0x0D, uri.len() as u8 + 1, 0][..], uri.as_bytes()].concat()
}

#[test]
fn a_direct_connection_carries_what_is_known_of_its_peer() {
    // A dial that failed: only the URI, the state, the times and the error.
    let failed = BACnetSCDirectConnection {
        uri: URI.into(),
        connection_state: ScConnectionState::FAILED_TO_CONNECT,
        connect_timestamp: WHEN,
        disconnect_timestamp: UNSPECIFIED_DATE_TIME,
        peer_address: None,
        peer_vmac: None,
        peer_uuid: None,
        error: Some(LOST),
        error_details: None,
    };
    let failed_octets = [
        &uri_octets(URI)[..],
        &[0x19, 3], // connection-state [1]
        &framed(2, &WHEN_OCTETS),
        &framed(3, &NEVER_OCTETS),
        &framed(7, &LOST_OCTETS),
    ]
    .concat();
    // A connection this port accepted: an empty URI and every peer field.
    let accepted = BACnetSCDirectConnection {
        uri: String::new(),
        connection_state: ScConnectionState::CONNECTED,
        connect_timestamp: WHEN,
        disconnect_timestamp: UNSPECIFIED_DATE_TIME,
        peer_address: Some(peer()),
        peer_vmac: Some(VMAC),
        peer_uuid: Some(UUID),
        error: None,
        error_details: None,
    };
    let accepted_octets = [
        &[0x09, 0][..], // uri [0]: the character set octet alone
        &[0x19, 1],
        &framed(2, &WHEN_OCTETS),
        &framed(3, &NEVER_OCTETS),
        &framed(4, &PEER_OCTETS),
        &octets(5, &VMAC),
        &octets(6, &UUID),
    ]
    .concat();
    // Everything at once, and the VMAC with no address before it.
    let dropped = BACnetSCDirectConnection {
        uri: URI.into(),
        connection_state: ScConnectionState::DISCONNECTED_WITH_ERRORS,
        disconnect_timestamp: WHEN,
        peer_address: None,
        error: Some(LOST),
        error_details: Some("lost".into()),
        ..accepted.clone()
    };
    let dropped_octets = [
        &uri_octets(URI)[..],
        &[0x19, 2],
        &framed(2, &WHEN_OCTETS),
        &framed(3, &WHEN_OCTETS),
        &octets(5, &VMAC),
        &octets(6, &UUID),
        &framed(7, &LOST_OCTETS),
        &lost_text(8),
    ]
    .concat();
    for (bytes, value) in [
        (&failed_octets, &failed),
        (&accepted_octets, &accepted),
        (&dropped_octets, &dropped),
    ] {
        let mut buf = BytesMut::new();
        encode_sc_direct_connection(&mut buf, value).unwrap();
        assert_eq!(&buf[..], &bytes[..], "{value:?}");
        assert_eq!(
            decode_sc_direct_connection(bytes, 0).unwrap(),
            (value.clone(), bytes.len())
        );
        prefixes_never_panic(bytes, decode_sc_direct_connection);
    }
    // A list is the elements one after another: a record that ends without
    // an error is followed by the next one's URI under context tag 0.
    let list = [accepted.clone(), failed.clone(), dropped.clone()];
    let mut buf = BytesMut::new();
    encode_sc_direct_connection_list(&mut buf, &list).unwrap();
    assert_eq!(
        &buf[..],
        [&accepted_octets[..], &failed_octets, &dropped_octets].concat()
    );
    assert_eq!(decode_sc_direct_connection_list(&buf).unwrap(), list);
    assert_eq!(decode_sc_direct_connection_list(&[]).unwrap(), Vec::new());
}

#[test]
fn a_direct_connection_refuses_malformed_members() {
    let head = [
        &uri_octets(URI)[..],
        &[0x19, 1],
        &framed(2, &WHEN_OCTETS),
        &framed(3, &NEVER_OCTETS),
    ]
    .concat();
    assert!(decode_sc_direct_connection(&head, 0).is_ok());
    let cases: Vec<(&str, Vec<u8>)> = vec![
        // The URI left out.
        ("no uri", head[uri_octets(URI).len()..].to_vec()),
        // The URI's length runs past the data.
        ("truncated uri", vec![0x0D, 200, 0, b'w', b's', b's']),
        // The URI as an OCTET STRING frame: an opening tag.
        ("framed uri", [&[0x0E, 0x0F][..], &head[..]].concat()),
        // The UUID before the VMAC.
        (
            "uuid first",
            [&head[..], &octets(6, &UUID), &octets(5, &VMAC)].concat(),
        ),
        // A VMAC of four octets.
        ("short vmac", [&head[..], &[0x5C, 1, 2, 3, 4]].concat()),
        // A UUID of seventeen octets.
        ("long uuid", [&head[..], &octets(6, &[0; 17])].concat()),
        // The peer address never closes.
        (
            "unclosed address",
            [&head[..], &[0x4E], &PEER_OCTETS].concat(),
        ),
        // The peer address holds an IP address of three octets.
        (
            "bad address",
            [
                &head[..],
                &framed(4, &[0x0E, 0x1B, 10, 0, 0, 0x0F, 0x19, 80]),
            ]
            .concat(),
        ),
        // An error that never closes.
        (
            "unclosed error",
            [&head[..], &[0x7E], &LOST_OCTETS].concat(),
        ),
    ];
    for (name, bytes) in cases {
        let decoded = decode_sc_direct_connection(&bytes, 0);
        // A decoder that stops before the fault leaves octets unused, which
        // the list decoder then refuses.
        let whole = decoded.is_ok_and(|(_, used)| used == bytes.len());
        assert!(!whole, "{name}");
        assert!(
            decode_sc_direct_connection_list(&bytes).is_err(),
            "{name} in a list"
        );
    }
}

#[test]
fn a_failed_request_always_has_its_error() {
    let full = BACnetSCFailedConnectionRequest {
        timestamp: WHEN,
        peer_address: peer(),
        peer_vmac: Some(VMAC),
        peer_uuid: Some(UUID),
        error: LOST,
        error_details: Some("lost".into()),
    };
    let full_octets = [
        &framed(0, &WHEN_OCTETS)[..],
        &framed(1, &PEER_OCTETS),
        &octets(2, &VMAC),
        &octets(3, &UUID),
        &framed(4, &LOST_OCTETS),
        &lost_text(5),
    ]
    .concat();
    // A peer that never sent a Connect-Request: no VMAC, no UUID.
    let bare = BACnetSCFailedConnectionRequest {
        peer_vmac: None,
        peer_uuid: None,
        error_details: None,
        ..full.clone()
    };
    let bare_octets = [
        &framed(0, &WHEN_OCTETS)[..],
        &framed(1, &PEER_OCTETS),
        &framed(4, &LOST_OCTETS),
    ]
    .concat();
    for (bytes, value) in [(&full_octets, &full), (&bare_octets, &bare)] {
        let mut buf = BytesMut::new();
        encode_sc_failed_connection_request(&mut buf, value).unwrap();
        assert_eq!(&buf[..], &bytes[..], "{value:?}");
        assert_eq!(
            decode_sc_failed_connection_request(bytes, 0).unwrap(),
            (value.clone(), bytes.len())
        );
        prefixes_never_panic(bytes, decode_sc_failed_connection_request);
    }
    let list = [bare_octets.clone(), full_octets.clone()].concat();
    assert_eq!(
        decode_sc_failed_connection_request_list(&list).unwrap(),
        vec![bare, full]
    );
    // The error left out, and the address left out.
    for bytes in [
        [&framed(0, &WHEN_OCTETS)[..], &framed(1, &PEER_OCTETS)].concat(),
        [&framed(0, &WHEN_OCTETS)[..], &framed(4, &LOST_OCTETS)].concat(),
        [
            &framed(0, &WHEN_OCTETS)[..],
            &framed(1, &PEER_OCTETS),
            &octets(2, &VMAC[..5]),
            &framed(4, &LOST_OCTETS),
        ]
        .concat(),
    ] {
        assert!(decode_sc_failed_connection_request(&bytes, 0).is_err());
    }
}

#[test]
fn a_health_value_is_a_time_a_result_and_what_went_wrong() {
    // SUCCESS (84) under class OBJECT (1): a port with no error.
    let well = BACnetHealth {
        timestamp: UNSPECIFIED_DATE_TIME,
        result: (ErrorClass::OBJECT, ErrorCode::SUCCESS),
        property: None,
        details: None,
    };
    let well_octets = [
        &framed(0, &NEVER_OCTETS)[..],
        &framed(1, &[0x91, 1, 0x91, 84]),
    ]
    .concat();
    // SC_Primary_Hub_URI is 4194325, 0x400015: three octets.
    let ill = BACnetHealth {
        timestamp: WHEN,
        result: LOST,
        property: Some(PropertyIdentifier::SC_PRIMARY_HUB_URI),
        details: Some("lost".into()),
    };
    let ill_octets = [
        &framed(0, &WHEN_OCTETS)[..],
        &framed(1, &LOST_OCTETS),
        &[0x2B, 0x40, 0x00, 0x15],
        &lost_text(3),
    ]
    .concat();
    // Details with no property.
    let vague = BACnetHealth {
        property: None,
        ..ill.clone()
    };
    let vague_octets = [
        &framed(0, &WHEN_OCTETS)[..],
        &framed(1, &LOST_OCTETS),
        &lost_text(3),
    ]
    .concat();
    for (bytes, value) in [
        (&well_octets, &well),
        (&ill_octets, &ill),
        (&vague_octets, &vague),
    ] {
        let mut buf = BytesMut::new();
        encode_health(&mut buf, value).unwrap();
        assert_eq!(&buf[..], &bytes[..], "{value:?}");
        assert_eq!(
            decode_health(bytes, 0).unwrap(),
            (value.clone(), bytes.len())
        );
        prefixes_never_panic(bytes, decode_health);
    }
    for (name, bytes) in [
        ("no result", framed(0, &WHEN_OCTETS)),
        ("no time", framed(1, &LOST_OCTETS)),
        (
            "result first",
            [&framed(1, &LOST_OCTETS)[..], &framed(0, &WHEN_OCTETS)].concat(),
        ),
        (
            "empty property",
            [
                &framed(0, &WHEN_OCTETS)[..],
                &framed(1, &LOST_OCTETS),
                &[0x28],
            ]
            .concat(),
        ),
        (
            "wide property",
            [
                &framed(0, &WHEN_OCTETS)[..],
                &framed(1, &LOST_OCTETS),
                &[0x2D, 5, 1, 0, 0, 0, 0],
            ]
            .concat(),
        ),
    ] {
        assert!(decode_health(&bytes, 0).is_err(), "{name}");
    }
}

#[test]
fn an_encoder_appends_to_what_the_buffer_holds() {
    let mut buf = BytesMut::from(&b"kept"[..]);
    let (value, _) = function_connection();
    encode_sc_hub_function_connection(&mut buf, &value).unwrap();
    assert!(buf.starts_with(b"kept"));
    assert_eq!(buf.len(), 4 + function_connection().1.len());
}
