//! `read` of a BACnet/SC Network Port's status rows (#2852): each record
//! decoded as the shared formatter writes it, every record of a list on its
//! own item, and the JSON's typed fields.

use bacnet_encoding::constructed::{
    encode_health, encode_sc_failed_connection_request, encode_sc_hub_connection,
};
use bacnet_ops::format::Datum;
use bacnet_types::constructed::{
    BACnetHealth, BACnetHostAddress, BACnetHostNPort, BACnetSCFailedConnectionRequest,
    BACnetSCHubConnection,
};
use bacnet_types::enums::{ErrorClass, ErrorCode, ScConnectionState};
use bacnet_types::primitives::{Date, Time};
use bytes::BytesMut;

use super::*;

const PORT: ObjectType = ObjectType::NETWORK_PORT;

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

#[test]
fn a_hub_connection_reads_as_its_state_and_times() {
    let mut buf = BytesMut::new();
    encode_sc_hub_connection(
        &mut buf,
        &BACnetSCHubConnection {
            connection_state: ScConnectionState::CONNECTED,
            connect_timestamp: at(10, 0),
            ..BACnetSCHubConnection::NEVER
        },
    )
    .unwrap();
    let value = read_value(
        &formatter(PORT),
        PropertyIdentifier::SC_PRIMARY_HUB_CONNECTION_STATUS,
        None,
        buf.to_vec(),
    );
    assert_eq!(
        value.text,
        "connected: connect 2026-12-11 Fri 10:00, disconnect unspecified"
    );
    // The CLI's front ends show it as device text.
    assert!(value.may_hold_device_text());
    let Datum::Constructed {
        element,
        fields: Some(fields),
        ..
    } = &value.data
    else {
        panic!("{:?}", value.data);
    };
    assert_eq!(element, "sc-hub-connection");
    let json = serde_json::to_value(fields).unwrap();
    assert_eq!(
        json["connection_state"],
        serde_json::json!({"value": 1, "name": "connected"})
    );
}

/// Each refused request is its own item, with the peer's address; health
/// names its result and the property it is about.
#[test]
fn failed_requests_split_into_items_and_health_names_its_property() {
    let mut buf = BytesMut::new();
    for port in [51000, 51001] {
        encode_sc_failed_connection_request(
            &mut buf,
            &BACnetSCFailedConnectionRequest {
                timestamp: at(10, 2),
                peer_address: BACnetHostNPort {
                    host: BACnetHostAddress::Ip([192, 0, 2, 9].into()),
                    port,
                },
                peer_vmac: None,
                peer_uuid: None,
                error: (ErrorClass::COMMUNICATION, ErrorCode::TLS_ERROR),
                error_details: None,
            },
        )
        .unwrap();
    }
    let (items, rest) = format_items(
        &formatter(PORT),
        PropertyIdentifier::SC_FAILED_CONNECTION_REQUESTS,
        &buf,
    );
    assert_eq!(rest, None);
    assert_eq!(
        items,
        [
            "at 2026-12-11 Fri 10:02, peer 192.0.2.9:51000, error communication:tls-error",
            "at 2026-12-11 Fri 10:02, peer 192.0.2.9:51001, error communication:tls-error",
        ]
    );
    let mut buf = BytesMut::new();
    encode_health(
        &mut buf,
        &BACnetHealth {
            timestamp: at(11, 0),
            result: (ErrorClass::PROPERTY, ErrorCode::VALUE_OUT_OF_RANGE),
            property: Some(PropertyIdentifier::SC_HUB_FUNCTION_BINDING),
            details: Some("port \u{1b}[31m in use".into()),
        },
    )
    .unwrap();
    let value = read_value(
        &formatter(PORT),
        PropertyIdentifier::COMMAND_VALIDATION_RESULT,
        None,
        buf.to_vec(),
    );
    assert_eq!(
        value.text,
        "at 2026-12-11 Fri 11:00, result property:value-out-of-range, \
         property sc-hub-function-binding, details \"port \\u{1b}[31m in use\""
    );
}
