//! A BACnet/SC Network Port's status rows and a port's health (#2852) read
//! through the shared element table: each record a mapping with every key,
//! each keeping its octets, and a value that isn't the record to its last
//! octet left to the generic decoder.

use super::*;
use std::ffi::CStr;

use bacnet_encoding::constructed::{
    encode_health, encode_sc_direct_connection, encode_sc_failed_connection_request,
    encode_sc_hub_connection, encode_sc_hub_function_connection,
};
use bacnet_types::constructed::{
    BACnetHealth, BACnetHostAddress, BACnetHostNPort, BACnetSCDirectConnection,
    BACnetSCFailedConnectionRequest, BACnetSCHubConnection, BACnetSCHubFunctionConnection,
    UNSPECIFIED_DATE_TIME,
};
use bacnet_types::enums::{ErrorClass, ErrorCode, ScConnectionState};
use bacnet_types::primitives::{Date, Time};
use bytes::BytesMut;
use pyo3::types::{PyBytes, PyDict};

use crate::types::read_value::decode_read_value;
use crate::types::{IntEnumValue, PyPropertyIdentifier};

const PORT: ObjectType = ObjectType::NETWORK_PORT;
type P = PropertyIdentifier;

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

fn encoded<T>(values: &[T], encode: fn(&mut BytesMut, &T) -> Result<(), Error>) -> Vec<u8> {
    let mut buf = BytesMut::new();
    for value in values {
        encode(&mut buf, value).unwrap();
    }
    buf.to_vec()
}

/// Read `octets` from `property` of a Network Port and check its tag, that
/// `.value` equals `expected` (Python source, with the error pairs
/// `TIMEOUT`, `TLS`, `DUPLICATE` and `RANGE` and the property `PRIMARY_URI`
/// in scope, IntEnum members as a read gives them) and that `.octets` gives
/// the octets back unchanged.
fn assert_read(property: PropertyIdentifier, octets: &[u8], tag: &str, expected: &CStr) {
    Python::initialize();
    Python::attach(|py| {
        let value = decode_read_value(PORT, property, None, octets).unwrap();
        assert_eq!(value.tag_name(), tag);
        let value = Bound::new(py, value).unwrap();
        let read = value.getattr("value").unwrap();
        let locals = PyDict::new(py);
        for (name, class, code) in [
            ("TIMEOUT", ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT),
            ("TLS", ErrorClass::COMMUNICATION, ErrorCode::TLS_ERROR),
            (
                "DUPLICATE",
                ErrorClass::COMMUNICATION,
                ErrorCode::NODE_DUPLICATE_VMAC,
            ),
            ("RANGE", ErrorClass::PROPERTY, ErrorCode::VALUE_OUT_OF_RANGE),
        ] {
            locals
                .set_item(name, (IntEnumValue(class), IntEnumValue(code)))
                .unwrap();
        }
        locals
            .set_item(
                "PRIMARY_URI",
                PyPropertyIdentifier {
                    inner: P::SC_PRIMARY_HUB_URI,
                },
            )
            .unwrap();
        let expected = py.eval(expected, None, Some(&locals)).unwrap();
        assert!(read.eq(&expected).unwrap(), "{read} != {expected}");
        let back = value.getattr("octets").unwrap();
        assert_eq!(back.cast::<PyBytes>().unwrap().as_bytes(), octets);
    });
}

#[test]
fn hub_connections_read_as_mappings() {
    let record = BACnetSCHubConnection {
        connection_state: ScConnectionState::DISCONNECTED_WITH_ERRORS,
        connect_timestamp: at(10, 0),
        disconnect_timestamp: at(10, 5),
        error: Some((ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT)),
        error_details: Some("no ack".into()),
    };
    let octets = encoded(&[record], encode_sc_hub_connection);
    for property in [
        P::SC_PRIMARY_HUB_CONNECTION_STATUS,
        P::SC_FAILOVER_HUB_CONNECTION_STATUS,
    ] {
        assert_read(
            property,
            &octets,
            "sc_hub_connection",
            cr"{'connection_state': 'disconnected_with_errors',
                'connect_timestamp': ((2026, 12, 11, 5), (10, 0, 0, 0)),
                'disconnect_timestamp': ((2026, 12, 11, 5), (10, 5, 0, 0)),
                'error': TIMEOUT,
                'error_details': 'no ack'}",
        );
    }
    let never = encoded(&[BACnetSCHubConnection::NEVER], encode_sc_hub_connection);
    assert_read(
        P::SC_PRIMARY_HUB_CONNECTION_STATUS,
        &never,
        "sc_hub_connection",
        cr"{'connection_state': 'not_connected',
            'connect_timestamp': ((255, 255, 255, 255), (255, 255, 255, 255)),
            'disconnect_timestamp': ((255, 255, 255, 255), (255, 255, 255, 255)),
            'error': None, 'error_details': None}",
    );
    // A state the enumeration doesn't name reads as its number.
    let odd = BACnetSCHubConnection {
        connection_state: ScConnectionState::from_raw(9),
        ..BACnetSCHubConnection::NEVER
    };
    assert_read(
        P::SC_PRIMARY_HUB_CONNECTION_STATUS,
        &encoded(&[odd], encode_sc_hub_connection),
        "sc_hub_connection",
        cr"{'connection_state': 9,
            'connect_timestamp': ((255, 255, 255, 255), (255, 255, 255, 255)),
            'disconnect_timestamp': ((255, 255, 255, 255), (255, 255, 255, 255)),
            'error': None, 'error_details': None}",
    );
    // Trailing octets, or two records, leave the value to the generic
    // decoder with its octets.
    let trailing = [&never[..], &[0x21, 0x01]].concat();
    let two = [&never[..], &never[..]].concat();
    for octets in [trailing, two] {
        let value =
            decode_read_value(PORT, P::SC_PRIMARY_HUB_CONNECTION_STATUS, None, &octets).unwrap();
        assert_eq!(value.element(), None);
        assert_eq!(value.inner, PropertyValue::ApplicationData(octets));
    }
}

#[test]
fn the_port_lists_read_as_lists_of_mappings() {
    let vmac = [0x02, 0, 0, 0, 0, 0x1a];
    let uuid = [0x11; 16];
    let accepted = BACnetSCHubFunctionConnection {
        connection_state: ScConnectionState::CONNECTED,
        connect_timestamp: at(9, 30),
        disconnect_timestamp: UNSPECIFIED_DATE_TIME,
        peer_address: BACnetHostNPort {
            host: BACnetHostAddress::Ip([192, 0, 2, 7].into()),
            port: 47808,
        },
        peer_vmac: vmac,
        peer_uuid: uuid,
        error: None,
        error_details: None,
    };
    assert_read(
        P::SC_HUB_FUNCTION_CONNECTION_STATUS,
        &encoded(&[accepted], encode_sc_hub_function_connection),
        "list",
        cr"[{'connection_state': 'connected',
             'connect_timestamp': ((2026, 12, 11, 5), (9, 30, 0, 0)),
             'disconnect_timestamp': ((255, 255, 255, 255), (255, 255, 255, 255)),
             'peer_address': '192.0.2.7:47808',
             'peer_vmac': b'\x02\x00\x00\x00\x00\x1a', 'peer_uuid': b'\x11' * 16,
             'error': None, 'error_details': None}]",
    );
    let dialled = BACnetSCDirectConnection {
        uri: "wss://peer.example:4443".into(),
        connection_state: ScConnectionState::FAILED_TO_CONNECT,
        connect_timestamp: at(8, 15),
        disconnect_timestamp: UNSPECIFIED_DATE_TIME,
        peer_address: None,
        peer_vmac: None,
        peer_uuid: None,
        error: Some((ErrorClass::COMMUNICATION, ErrorCode::TLS_ERROR)),
        error_details: None,
    };
    let answered = BACnetSCDirectConnection {
        uri: String::new(),
        connection_state: ScConnectionState::CONNECTED,
        peer_address: Some(BACnetHostNPort {
            host: BACnetHostAddress::Name("peer.example".into()),
            port: 50123,
        }),
        peer_vmac: Some(vmac),
        peer_uuid: Some(uuid),
        error: None,
        ..dialled.clone()
    };
    assert_read(
        P::SC_DIRECT_CONNECT_CONNECTION_STATUS,
        &encoded(&[dialled, answered], encode_sc_direct_connection),
        "list",
        cr"[{'uri': 'wss://peer.example:4443', 'connection_state': 'failed_to_connect',
             'connect_timestamp': ((2026, 12, 11, 5), (8, 15, 0, 0)),
             'disconnect_timestamp': ((255, 255, 255, 255), (255, 255, 255, 255)),
             'peer_address': None, 'peer_vmac': None, 'peer_uuid': None,
             'error': TLS,
             'error_details': None},
            {'uri': '', 'connection_state': 'connected',
             'connect_timestamp': ((2026, 12, 11, 5), (8, 15, 0, 0)),
             'disconnect_timestamp': ((255, 255, 255, 255), (255, 255, 255, 255)),
             'peer_address': 'peer.example:50123',
             'peer_vmac': b'\x02\x00\x00\x00\x00\x1a', 'peer_uuid': b'\x11' * 16,
             'error': None, 'error_details': None}]",
    );
    let refused = BACnetSCFailedConnectionRequest {
        timestamp: at(10, 2),
        peer_address: BACnetHostNPort {
            host: BACnetHostAddress::Ip("2001:db8::9".parse().unwrap()),
            port: 51000,
        },
        peer_vmac: Some(vmac),
        peer_uuid: None,
        error: (ErrorClass::COMMUNICATION, ErrorCode::NODE_DUPLICATE_VMAC),
        error_details: Some("VMAC in use".into()),
    };
    assert_read(
        P::SC_FAILED_CONNECTION_REQUESTS,
        &encoded(&[refused], encode_sc_failed_connection_request),
        "list",
        cr"[{'timestamp': ((2026, 12, 11, 5), (10, 2, 0, 0)),
             'peer_address': '[2001:db8::9]:51000',
             'peer_vmac': b'\x02\x00\x00\x00\x00\x1a', 'peer_uuid': None,
             'error': DUPLICATE,
             'error_details': 'VMAC in use'}]",
    );
    // An empty list is an empty list.
    assert_read(P::SC_FAILED_CONNECTION_REQUESTS, &[], "list", c"[]");
}

#[test]
fn health_reads_as_a_mapping() {
    let health = BACnetHealth {
        timestamp: at(11, 0),
        result: (ErrorClass::PROPERTY, ErrorCode::VALUE_OUT_OF_RANGE),
        property: Some(P::SC_PRIMARY_HUB_URI),
        details: Some("no such host".into()),
    };
    let octets = encoded(&[health], encode_health);
    for property in [P::CURRENT_HEALTH, P::COMMAND_VALIDATION_RESULT] {
        assert_read(
            property,
            &octets,
            "health",
            cr"{'timestamp': ((2026, 12, 11, 5), (11, 0, 0, 0)),
                'result': RANGE,
                'property': PRIMARY_URI, 'details': 'no such host'}",
        );
    }
}
