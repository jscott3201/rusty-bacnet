//! The BACnet/SC status rows as text and typed data (#2852): hand-built
//! octets, values the stack's own encoders write (the ones a Network Port
//! serves), and what a hostile device can send.

use bacnet_encoding::constructed::{
    encode_health, encode_sc_direct_connection, encode_sc_failed_connection_request,
    encode_sc_hub_connection, encode_sc_hub_function_connection,
};
use bacnet_types::constructed::{
    BACnetHealth, BACnetHostAddress, BACnetHostNPort, BACnetSCDirectConnection,
    BACnetSCFailedConnectionRequest, BACnetSCHubConnection, BACnetSCHubFunctionConnection,
    UNSPECIFIED_DATE_TIME,
};
use bacnet_types::enums::{
    ErrorClass, ErrorCode, ObjectType, PropertyIdentifier, ScConnectionState,
};
use bacnet_types::primitives::{Date, Time};
use bytes::BytesMut;
use serde_json::json;

use super::super::{Datum, Floats, StateTexts, ValueFormat, is_unsafe_on_screen};
use super::*;

type P = PropertyIdentifier;
const NP: ObjectType = ObjectType::NETWORK_PORT;

/// 2026-12-11, a Friday, at `hour`:`minute`.
fn at(hour: u8, minute: u8) -> (Date, Time) {
    (
        Date {
            year: 126,
            month: 12,
            day: 11,
            day_of_week: 5,
        },
        Time {
            hour,
            minute,
            second: 0,
            hundredths: 0,
        },
    )
}

fn text(property: PropertyIdentifier, octets: &[u8]) -> String {
    let texts = StateTexts::default();
    ValueFormat::new(NP, &texts, Floats::Exact)
        .whole_lists()
        .value(property, octets)
}

fn compact(property: PropertyIdentifier, octets: &[u8]) -> String {
    let texts = StateTexts::default();
    ValueFormat::new(NP, &texts, Floats::Display).value(property, octets)
}

fn data(property: PropertyIdentifier, octets: &[u8]) -> serde_json::Value {
    let texts = StateTexts::default();
    let datum = ValueFormat::new(NP, &texts, Floats::Exact).data(property, octets);
    serde_json::to_value(datum).unwrap()
}

fn octets<T>(values: &[T], encode: fn(&mut BytesMut, &T) -> Result<(), Error>) -> Vec<u8> {
    let mut buf = BytesMut::new();
    for value in values {
        encode(&mut buf, value).unwrap();
    }
    buf.to_vec()
}

fn ip(last: u8, port: u16) -> BACnetHostNPort {
    BACnetHostNPort {
        host: BACnetHostAddress::Ip([192, 0, 2, last].into()),
        port,
    }
}

const VMAC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x1a];
const UUID: [u8; 16] = [
    0x6f, 0x1c, 0x2a, 0x9e, 0x44, 0x07, 0x4b, 0x3d, 0x9a, 0x51, 0x0e, 0x7c, 0x88, 0x21, 0xd4, 0x0b,
];

/// A hub connection's octets written out by hand, as a device sends them:
/// the state, both times, then the error and its details.
#[test]
fn a_hub_connection_from_hand_built_octets() {
    let mut octets = vec![0x09, 0x02]; // [0] disconnected-with-errors
    octets.extend([0x1E, 0xA4, 126, 12, 11, 5, 0xB4, 10, 0, 0, 0, 0x1F]);
    octets.extend([0x2E, 0xA4, 126, 12, 11, 5, 0xB4, 10, 5, 30, 0, 0x2F]);
    // [3] communication / timeout.
    octets.extend([0x3E, 0x91, 7, 0x91, 30, 0x3F]);
    // [4] "no ack", a character string in UTF-8.
    octets.extend([0x4D, 7, 0, b'n', b'o', b' ', b'a', b'c', b'k']);
    let shown = "disconnected-with-errors: connect 2026-12-11 Fri 10:00, \
                 disconnect 2026-12-11 Fri 10:05:30, error communication:timeout, \
                 details \"no ack\"";
    for property in [
        P::SC_PRIMARY_HUB_CONNECTION_STATUS,
        P::SC_FAILOVER_HUB_CONNECTION_STATUS,
    ] {
        assert_eq!(text(property, &octets), shown);
        assert_eq!(compact(property, &octets), shown);
    }
    assert_eq!(
        data(P::SC_PRIMARY_HUB_CONNECTION_STATUS, &octets),
        json!({
            "element": "sc-hub-connection",
            "text": shown,
            "fields": {
                "connection_state": {"value": 2, "name": "disconnected-with-errors"},
                "connect_timestamp": {"element": "date-time", "text": "2026-12-11 Fri 10:00"},
                "disconnect_timestamp":
                    {"element": "date-time", "text": "2026-12-11 Fri 10:05:30"},
                "error_class": {"value": 7, "name": "communication"},
                "error_code": {"value": 30, "name": "timeout"},
                "error_details": "no ack",
            },
        })
    );
    // The same record, written by the encoder a Network Port serves with.
    let record = BACnetSCHubConnection {
        connection_state: ScConnectionState::DISCONNECTED_WITH_ERRORS,
        connect_timestamp: at(10, 0),
        disconnect_timestamp: (
            at(10, 5).0,
            Time {
                second: 30,
                ..at(10, 5).1
            },
        ),
        error: Some((ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT)),
        error_details: Some("no ack".into()),
    };
    assert_eq!(
        octets,
        self::octets(std::slice::from_ref(&record), encode_sc_hub_connection)
    );
    assert_eq!(hub_connection_text(&record), shown);
}

#[test]
fn a_connected_hub_has_no_error_and_a_never_connected_one_no_times() {
    let connected = BACnetSCHubConnection {
        connection_state: ScConnectionState::CONNECTED,
        connect_timestamp: at(10, 0),
        ..BACnetSCHubConnection::NEVER
    };
    assert_eq!(
        text(
            P::SC_PRIMARY_HUB_CONNECTION_STATUS,
            &octets(&[connected], encode_sc_hub_connection)
        ),
        "connected: connect 2026-12-11 Fri 10:00, disconnect unspecified"
    );
    let never = octets(&[BACnetSCHubConnection::NEVER], encode_sc_hub_connection);
    assert_eq!(
        text(P::SC_FAILOVER_HUB_CONNECTION_STATUS, &never),
        "not-connected: connect unspecified, disconnect unspecified"
    );
    // A state the enumeration doesn't name is shown by its number.
    let odd = BACnetSCHubConnection {
        connection_state: ScConnectionState::from_raw(7),
        ..BACnetSCHubConnection::NEVER
    };
    let shown = text(
        P::SC_PRIMARY_HUB_CONNECTION_STATUS,
        &octets(&[odd], encode_sc_hub_connection),
    );
    assert!(shown.starts_with("state 7: connect"), "{shown}");
}

#[test]
fn hub_function_connections_name_their_peers() {
    let records = [
        BACnetSCHubFunctionConnection {
            connection_state: ScConnectionState::CONNECTED,
            connect_timestamp: at(9, 30),
            disconnect_timestamp: UNSPECIFIED_DATE_TIME,
            peer_address: ip(7, 47808),
            peer_vmac: VMAC,
            peer_uuid: UUID,
            error: None,
            error_details: None,
        },
        BACnetSCHubFunctionConnection {
            connection_state: ScConnectionState::DISCONNECTED_WITH_ERRORS,
            connect_timestamp: at(9, 0),
            disconnect_timestamp: at(9, 10),
            peer_address: BACnetHostNPort {
                host: BACnetHostAddress::Ip("2001:db8::8".parse().unwrap()),
                port: 443,
            },
            peer_vmac: [0x02, 0, 0, 0, 0, 0x1b],
            peer_uuid: [0x11; 16],
            error: Some((ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT)),
            error_details: Some("no heartbeat".into()),
        },
    ];
    let octets = octets(&records, encode_sc_hub_function_connection);
    assert_eq!(
        text(P::SC_HUB_FUNCTION_CONNECTION_STATUS, &octets),
        "[connected: connect 2026-12-11 Fri 09:30, disconnect unspecified, \
         peer 192.0.2.7:47808, vmac 02:00:00:00:00:1a, \
         uuid 6f1c2a9e-4407-4b3d-9a51-0e7c8821d40b; \
         disconnected-with-errors: connect 2026-12-11 Fri 09:00, \
         disconnect 2026-12-11 Fri 09:10, peer [2001:db8::8]:443, \
         vmac 02:00:00:00:00:1b, uuid 11111111-1111-1111-1111-111111111111, \
         error communication:timeout, details \"no heartbeat\"]"
    );
    let json = data(P::SC_HUB_FUNCTION_CONNECTION_STATUS, &octets);
    let first = &json[0]["fields"];
    assert_eq!(json[0]["element"], json!("sc-hub-function-connection"));
    assert_eq!(first["peer_address"], json!("192.0.2.7:47808"));
    assert_eq!(first["peer_vmac"], json!({"octets": "02000000001a"}));
    assert_eq!(
        first["peer_uuid"],
        json!({"octets": "6f1c2a9e44074b3d9a510e7c8821d40b"})
    );
    assert!(first.get("error_class").is_none(), "{first}");
}

#[test]
fn direct_connections_say_which_end_dialled() {
    let records = [
        BACnetSCDirectConnection {
            uri: "wss://peer.example:4443".into(),
            connection_state: ScConnectionState::FAILED_TO_CONNECT,
            connect_timestamp: at(8, 15),
            disconnect_timestamp: UNSPECIFIED_DATE_TIME,
            peer_address: None,
            peer_vmac: None,
            peer_uuid: None,
            error: Some((ErrorClass::COMMUNICATION, ErrorCode::TLS_ERROR)),
            error_details: None,
        },
        BACnetSCDirectConnection {
            uri: String::new(),
            connection_state: ScConnectionState::CONNECTED,
            connect_timestamp: at(8, 20),
            disconnect_timestamp: UNSPECIFIED_DATE_TIME,
            peer_address: Some(ip(9, 50123)),
            peer_vmac: Some(VMAC),
            peer_uuid: Some(UUID),
            error: None,
            error_details: None,
        },
    ];
    let octets = octets(&records, encode_sc_direct_connection);
    assert_eq!(
        text(P::SC_DIRECT_CONNECT_CONNECTION_STATUS, &octets),
        "[failed-to-connect: uri \"wss://peer.example:4443\", connect 2026-12-11 Fri 08:15, \
         disconnect unspecified, error communication:tls-error; \
         connected: accepted, connect 2026-12-11 Fri 08:20, disconnect unspecified, \
         peer 192.0.2.9:50123, vmac 02:00:00:00:00:1a, \
         uuid 6f1c2a9e-4407-4b3d-9a51-0e7c8821d40b]"
    );
    let json = data(P::SC_DIRECT_CONNECT_CONNECTION_STATUS, &octets);
    assert_eq!(json[0]["fields"]["uri"], json!("wss://peer.example:4443"));
    assert_eq!(json[1]["fields"]["uri"], json!(""));
    assert_eq!(
        json[0]["fields"]["error_code"],
        json!({"value": 188, "name": "tls-error"})
    );
}

#[test]
fn failed_requests_and_health_are_their_fields() {
    let refused = [BACnetSCFailedConnectionRequest {
        timestamp: at(10, 2),
        peer_address: ip(9, 51000),
        peer_vmac: Some(VMAC),
        peer_uuid: None,
        error: (ErrorClass::COMMUNICATION, ErrorCode::NODE_DUPLICATE_VMAC),
        error_details: Some("VMAC in use".into()),
    }];
    assert_eq!(
        text(
            P::SC_FAILED_CONNECTION_REQUESTS,
            &octets(&refused, encode_sc_failed_connection_request)
        ),
        "[at 2026-12-11 Fri 10:02, peer 192.0.2.9:51000, vmac 02:00:00:00:00:1a, \
         error communication:node-duplicate-vmac, details \"VMAC in use\"]"
    );
    let healthy = BACnetHealth {
        timestamp: at(11, 0),
        result: (ErrorClass::OBJECT, ErrorCode::SUCCESS),
        property: None,
        details: None,
    };
    let faulty = BACnetHealth {
        timestamp: UNSPECIFIED_DATE_TIME,
        result: (ErrorClass::PROPERTY, ErrorCode::VALUE_OUT_OF_RANGE),
        property: Some(P::SC_PRIMARY_HUB_URI),
        details: Some("no such host".into()),
    };
    assert_eq!(
        text(P::CURRENT_HEALTH, &octets(&[healthy], encode_health)),
        "at 2026-12-11 Fri 11:00, result object:success"
    );
    let faulty = octets(&[faulty], encode_health);
    assert_eq!(
        text(P::COMMAND_VALIDATION_RESULT, &faulty),
        "at unspecified, result property:value-out-of-range, property sc-primary-hub-uri, \
         details \"no such host\""
    );
    assert_eq!(
        data(P::COMMAND_VALIDATION_RESULT, &faulty)["fields"],
        json!({
            "timestamp": {"element": "date-time", "text": "unspecified"},
            "result_class": {"value": 2, "name": "property"},
            "result_code": {"value": 37, "name": "value-out-of-range"},
            "property": {"value": 4194325, "name": "sc-primary-hub-uri"},
            "details": "no such host",
        })
    );
}

/// A value that doesn't decode to its last octet is never shown half
/// decoded: trailing octets, a record cut short, and one bad record in a
/// list all leave the value to the generic view.
#[test]
fn a_value_that_does_not_decode_whole_falls_back() {
    let one = octets(&[BACnetSCHubConnection::NEVER], encode_sc_hub_connection);
    let trailing = [one.as_slice(), &[0x21, 0x01]].concat();
    let shown = text(P::SC_PRIMARY_HUB_CONNECTION_STATUS, &trailing);
    assert!(!shown.contains("not-connected"), "{shown}");
    assert!(
        !matches!(
            ValueFormat::new(NP, &StateTexts::default(), Floats::Exact)
                .data(P::SC_PRIMARY_HUB_CONNECTION_STATUS, &trailing),
            Datum::Constructed { ref element, .. } if element == "sc-hub-connection"
        ),
        "{trailing:?}"
    );
    let cut = one.get(..one.len() - 1).unwrap();
    assert!(!text(P::SC_PRIMARY_HUB_CONNECTION_STATUS, cut).contains("not-connected"));
    // Two whole records where one is expected are shown as the two, as
    // any single element the device sends twice is.
    let two = [one.as_slice(), &one].concat();
    assert_eq!(
        text(P::SC_FAILOVER_HUB_CONNECTION_STATUS, &two),
        "[not-connected: connect unspecified, disconnect unspecified; \
         not-connected: connect unspecified, disconnect unspecified]"
    );
    let refused = BACnetSCFailedConnectionRequest {
        timestamp: at(10, 2),
        peer_address: ip(9, 51000),
        peer_vmac: None,
        peer_uuid: None,
        error: (ErrorClass::COMMUNICATION, ErrorCode::TLS_ERROR),
        error_details: None,
    };
    let good = octets(&[refused], encode_sc_failed_connection_request);
    // A VMAC of five octets, under [2], after a good record.
    let bad = [
        good.as_slice(),
        &good[..good.len() - 6],
        &[0x2D, 5, 1, 2, 3, 4, 5],
        &good[good.len() - 6..],
    ]
    .concat();
    let shown = text(P::SC_FAILED_CONNECTION_REQUESTS, &bad);
    assert!(!shown.contains("tls-error"), "{shown}");
}

/// Strings a peer chose are quoted, escaped and cut: a long URI, details
/// with a terminal escape and a newline, and a host name with a
/// bidirectional override.
#[test]
fn peer_strings_are_quoted_escaped_and_cut() {
    let long = format!("wss://{}.example", "a".repeat(1000));
    let record = BACnetSCDirectConnection {
        uri: long.clone(),
        connection_state: ScConnectionState::DISCONNECTED_WITH_ERRORS,
        connect_timestamp: at(8, 0),
        disconnect_timestamp: at(8, 1),
        peer_address: Some(BACnetHostNPort {
            host: BACnetHostAddress::Name("evil\u{202E}moc.example".into()),
            port: 443,
        }),
        peer_vmac: None,
        peer_uuid: None,
        error: Some((ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT)),
        error_details: Some("\u{1b}[2Jgone\nnext line".into()),
    };
    let octets = octets(&[record], encode_sc_direct_connection);
    let shown = text(P::SC_DIRECT_CONNECT_CONNECTION_STATUS, &octets);
    let kept: String = long.chars().take(MAX_PEER_TEXT_CHARS).collect();
    assert!(shown.contains(&format!("uri \"{kept}\"…,")), "{shown}");
    assert!(!shown.contains(&long), "{shown}");
    assert!(
        shown.contains(r#"details "\u{1b}[2Jgone\u{a}next line""#),
        "{shown}"
    );
    assert!(
        shown.contains(r#"peer "evil\u{202e}moc.example":443"#),
        "{shown}"
    );
    assert!(!shown.chars().any(is_unsafe_on_screen), "{shown:?}");
    let json = data(P::SC_DIRECT_CONNECT_CONNECTION_STATUS, &octets);
    let uri = json[0]["fields"]["uri"].as_str().unwrap();
    assert_eq!(uri.chars().count(), MAX_PEER_TEXT_CHARS + 1);
    assert!(uri.ends_with('…'));
    // The typed data keeps the device's characters, for the JSON writer
    // and the MCP envelopes to escape.
    assert_eq!(
        json[0]["fields"]["error_details"],
        json!("\u{1b}[2Jgone\nnext line")
    );
}

/// A list longer than the records shown writes out the first of them and
/// counts the rest, in the text and in the typed data; a shorter one is
/// whole.
#[test]
fn a_long_list_is_cut_and_counted() {
    let record = |n: u16| BACnetSCFailedConnectionRequest {
        timestamp: at(10, 2),
        peer_address: ip(9, n),
        peer_vmac: None,
        peer_uuid: None,
        error: (ErrorClass::COMMUNICATION, ErrorCode::TLS_ERROR),
        error_details: None,
    };
    let total = MAX_RECORDS_SHOWN + 76;
    let records: Vec<_> = (0..total)
        .map(|n| record(u16::try_from(n).unwrap()))
        .collect();
    let octets = octets(&records, encode_sc_failed_connection_request);
    let shown = text(P::SC_FAILED_CONNECTION_REQUESTS, &octets);
    assert!(
        shown.ends_with(&format!("; +76 more] ({total} items)")),
        "{}",
        &shown[shown.len() - 80..]
    );
    let last_shown = format!("peer 192.0.2.9:{}", MAX_RECORDS_SHOWN - 1);
    assert!(shown.contains(&last_shown));
    assert!(!shown.contains(&format!("peer 192.0.2.9:{MAX_RECORDS_SHOWN},")));
    // The compact view shows its first eight, the rest counted.
    let compact = compact(P::SC_FAILED_CONNECTION_REQUESTS, &octets);
    assert!(
        compact.ends_with(&format!("; +{} more] ({total} items)", total - 8)),
        "{compact}"
    );
    let json = data(P::SC_FAILED_CONNECTION_REQUESTS, &octets);
    let items = json.as_array().unwrap();
    assert_eq!(items.len(), MAX_RECORDS_SHOWN + 1);
    assert_eq!(
        items[MAX_RECORDS_SHOWN],
        json!({"element": "omitted", "text": "+76 more", "fields": {"count": 76}})
    );
    // The CLI's items: the records shown, then the count.
    let texts = StateTexts::default();
    let items = ValueFormat::new(NP, &texts, Floats::Exact)
        .constructed_items(P::SC_FAILED_CONNECTION_REQUESTS, &octets)
        .unwrap();
    assert_eq!(items.len(), MAX_RECORDS_SHOWN + 1);
    assert_eq!(items.last().unwrap(), "+76 more");
    // Exactly as many as are shown is whole.
    let whole = self::octets(
        &records[..MAX_RECORDS_SHOWN],
        encode_sc_failed_connection_request,
    );
    let shown = text(P::SC_FAILED_CONNECTION_REQUESTS, &whole);
    assert!(
        shown.ends_with("tls-error]"),
        "{}",
        &shown[shown.len() - 40..]
    );
    assert_eq!(
        data(P::SC_FAILED_CONNECTION_REQUESTS, &whole)
            .as_array()
            .unwrap()
            .len(),
        MAX_RECORDS_SHOWN
    );
}

/// A single value that a device sends as many records is cut as a list
/// is: its first records written out, then the count, in text and JSON.
#[test]
fn a_single_value_sent_as_many_records_is_cut_too() {
    let total = MAX_RECORDS_SHOWN + 5;
    let records = vec![BACnetSCHubConnection::NEVER; total];
    let octets = octets(&records, encode_sc_hub_connection);
    let shown = text(P::SC_PRIMARY_HUB_CONNECTION_STATUS, &octets);
    assert!(
        shown.ends_with(&format!("; +5 more] ({total} items)")),
        "{}",
        &shown[shown.len() - 60..]
    );
    let json = data(P::SC_PRIMARY_HUB_CONNECTION_STATUS, &octets);
    let items = json.as_array().unwrap();
    assert_eq!(items.len(), MAX_RECORDS_SHOWN + 1);
    assert_eq!(items[MAX_RECORDS_SHOWN]["text"], json!("+5 more"));
}

/// An empty list reads as one, and the rows are the Network Port's only:
/// another object's property with the same number keeps the generic view.
#[test]
fn an_empty_list_and_another_object_type() {
    assert_eq!(text(P::SC_DIRECT_CONNECT_CONNECTION_STATUS, &[]), "(empty)");
    let one = octets(&[BACnetSCHubConnection::NEVER], encode_sc_hub_connection);
    let texts = StateTexts::default();
    let device = ValueFormat::new(ObjectType::DEVICE, &texts, Floats::Exact)
        .value(P::SC_PRIMARY_HUB_CONNECTION_STATUS, &one);
    assert!(!device.contains("not-connected"), "{device}");
}

#[test]
fn identifiers_print_as_operators_write_them() {
    assert_eq!(vmac_text(&VMAC), "02:00:00:00:00:1a");
    assert_eq!(uuid_text(&UUID), "6f1c2a9e-4407-4b3d-9a51-0e7c8821d40b");
    assert_eq!(
        state_text(ScConnectionState::FAILED_TO_CONNECT),
        "failed-to-connect"
    );
    assert_eq!(
        error_text((ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT)),
        "communication:timeout"
    );
    assert_eq!(
        peer_address_text(&BACnetHostNPort {
            host: BACnetHostAddress::None,
            port: 1,
        }),
        "none"
    );
}

/// A Command_Validation_Result reads as a verdict: OBJECT and SUCCESS
/// passed, any other result failed with its property and details, and a
/// value that isn't one whole BACnetHealth keeps its octets.
#[test]
fn a_validation_result_is_a_verdict() {
    let passed = BACnetHealth {
        timestamp: at(11, 0),
        result: (ErrorClass::OBJECT, ErrorCode::SUCCESS),
        property: None,
        details: None,
    };
    let verdict = Verdict::of(&octets(std::slice::from_ref(&passed), encode_health));
    assert!(verdict.passed());
    assert_eq!(verdict.health(), Some(&passed));
    assert_eq!(
        verdict.to_string(),
        "passed: at 2026-12-11 Fri 11:00, result object:success"
    );

    let expired = BACnetHealth {
        timestamp: UNSPECIFIED_DATE_TIME,
        result: (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_EXPIRED),
        property: Some(P::OPERATIONAL_CERTIFICATE_FILE),
        details: Some("not after\u{1b}[2J".into()),
    };
    let verdict = Verdict::of(&octets(std::slice::from_ref(&expired), encode_health));
    assert!(!verdict.passed());
    assert_eq!(verdict, Verdict::Failed(expired));
    let shown = verdict.to_string();
    assert!(shown.starts_with("failed: at unspecified, result security:certificate-expired, property operational-certificate-file"), "{shown}");
    assert!(!shown.chars().any(is_unsafe_on_screen), "{shown}");

    let mut trailing = octets(&[passed], encode_health);
    trailing.push(0x00);
    let verdict = Verdict::of(&trailing);
    assert!(!verdict.passed());
    assert_eq!(verdict.health(), None);
    assert!(verdict.to_string().starts_with("undecoded: "), "{verdict}");
    assert_eq!(Verdict::of(&[]), Verdict::Undecoded(Vec::new()));
}
