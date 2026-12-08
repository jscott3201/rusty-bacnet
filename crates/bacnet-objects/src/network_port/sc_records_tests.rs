//! The connection record rows of a BACnet/SC port (#2852): what they read
//! with no link, what they read from one, and the bounds the port applies
//! to whatever a link hands it.
//!
//! The rows are reached at claim 24 past the port's refusal
//! (`claim_for_tests`, design note §4.3).

use super::*;
use bacnet_encoding::constructed::sc_port::{
    decode_sc_direct_connection, decode_sc_hub_connection,
};
use bacnet_types::constructed::{
    BACnetHostNPort, BACnetSCDirectConnection, BACnetSCHubConnection, UNSPECIFIED_DATE_TIME,
};
use bacnet_types::enums::{
    ErrorClass, ErrorCode, PropertyIdentifier as P, ScConnectionState as RowState,
    ScHubConnectorState,
};
use bacnet_types::primitives::{Date, Time};
use bacnet_types::sc_port::{
    MAX_DIRECT_CONNECTIONS_SERVED, MAX_ERROR_DETAILS, MAX_URI_OCTETS, ScActiveHub, ScPortSettings,
    ScPortStatus,
};
use std::sync::{Arc, Mutex};

const VMAC: [u8; 6] = [2; 6];

const WHEN: (Date, Time) = (
    Date {
        year: 126,
        month: 12,
        day: 7,
        day_of_week: 1,
    },
    Time {
        hour: 9,
        minute: 30,
        second: 0,
        hundredths: 0,
    },
);

/// A link's view whose records a test sets, with no bound of its own.
#[derive(Default)]
struct View {
    direct: bool,
    primary: Mutex<Option<BACnetSCHubConnection>>,
    connections: Mutex<Vec<BACnetSCDirectConnection>>,
}

impl ScPortStatus for View {
    fn hub_connector_state(&self) -> ScHubConnectorState {
        ScHubConnectorState::NO_HUB_CONNECTION
    }
    fn vmac(&self) -> Option<[u8; 6]> {
        Some(VMAC)
    }
    fn settings(&self) -> Option<ScPortSettings> {
        let mut settings = ScPortSettings::default();
        settings.direct_initiate = self.direct;
        Some(settings)
    }
    fn hub_connection(&self, hub: ScActiveHub) -> BACnetSCHubConnection {
        match (hub, self.primary.lock().unwrap().clone()) {
            (ScActiveHub::Primary, Some(record)) => record,
            _ => BACnetSCHubConnection::NEVER,
        }
    }
    fn direct_connections(&self) -> Vec<BACnetSCDirectConnection> {
        self.connections.lock().unwrap().clone()
    }
}

/// A view with only the methods a link must have: it keeps no records.
struct Bare;

impl ScPortStatus for Bare {
    fn hub_connector_state(&self) -> ScHubConnectorState {
        ScHubConnectorState::NO_HUB_CONNECTION
    }
    fn vmac(&self) -> Option<[u8; 6]> {
        None
    }
    fn settings(&self) -> Option<ScPortSettings> {
        let mut settings = ScPortSettings::default();
        settings.direct_accept_uris = Some(Vec::new());
        Some(settings)
    }
}

fn port_at_24(view: Option<Arc<dyn ScPortStatus>>) -> NetworkPortObject {
    let mut port = NetworkPortObject::new_sc(2, "port-2", 7, VMAC, 1476).unwrap();
    port.lend_sc_status_internal(view);
    port.claim_for_tests(ProtocolRevision::R24);
    port
}

fn hub(port: &NetworkPortObject, property: P) -> BACnetSCHubConnection {
    let PropertyValue::ApplicationData(octets) = port.read_property(property, None).unwrap() else {
        panic!("a hub connection record is one constructed value");
    };
    let (record, end) = decode_sc_hub_connection(&octets, 0).unwrap();
    assert_eq!(end, octets.len());
    record
}

fn direct(port: &NetworkPortObject) -> Vec<BACnetSCDirectConnection> {
    let row = port.read_property(P::SC_DIRECT_CONNECT_CONNECTION_STATUS, None);
    let PropertyValue::List(elements) = row.unwrap() else {
        panic!("the direct connection records are a list");
    };
    elements
        .into_iter()
        .map(|element| {
            let PropertyValue::ApplicationData(octets) = element else {
                panic!("each record is one constructed value");
            };
            let (record, end) = decode_sc_direct_connection(&octets, 0).unwrap();
            assert_eq!(end, octets.len());
            record
        })
        .collect()
}

fn connection(uri: &str) -> BACnetSCDirectConnection {
    BACnetSCDirectConnection {
        uri: uri.into(),
        connection_state: RowState::CONNECTED,
        connect_timestamp: WHEN,
        disconnect_timestamp: UNSPECIFIED_DATE_TIME,
        peer_address: Some(BACnetHostNPort::from_socket_addr(
            "192.0.2.9:47808".parse().unwrap(),
        )),
        peer_vmac: Some([9; 6]),
        peer_uuid: Some([8; 16]),
        error: None,
        error_details: None,
    }
}

/// A port never published, one published with no view and one whose link
/// keeps no records all read both hubs as never connected, and the direct
/// list, where the link makes direct connections, as empty.
#[test]
fn a_port_with_no_records_reads_hubs_never_connected() {
    let ports = [
        port_at_24(None),
        port_at_24(Some(Arc::new(Bare))),
        port_at_24(Some(Arc::new(View::default()))),
    ];
    for port in &ports {
        for property in [
            P::SC_PRIMARY_HUB_CONNECTION_STATUS,
            P::SC_FAILOVER_HUB_CONNECTION_STATUS,
        ] {
            let record = hub(port, property);
            assert_eq!(record, BACnetSCHubConnection::NEVER);
            assert_eq!(record.connection_state, RowState::NOT_CONNECTED);
            assert_eq!(record.connect_timestamp, UNSPECIFIED_DATE_TIME);
            assert_eq!(record.disconnect_timestamp, UNSPECIFIED_DATE_TIME);
        }
    }
    // Only the link that accepts direct connections has the list.
    let [unpublished, accepts, node_only] = &ports;
    assert!(direct(accepts).is_empty());
    for port in [unpublished, node_only] {
        let row = port.read_property(P::SC_DIRECT_CONNECT_CONNECTION_STATUS, None);
        assert!(row.unwrap_err().to_string().contains("unknown-property"));
    }
}

/// The rows are the link's records, read anew each time.
#[test]
fn the_rows_read_the_links_records_live() {
    let view = Arc::new(View {
        direct: true,
        ..View::default()
    });
    let port = port_at_24(Some(view.clone()));
    let failed = BACnetSCHubConnection {
        connection_state: RowState::FAILED_TO_CONNECT,
        connect_timestamp: WHEN,
        disconnect_timestamp: UNSPECIFIED_DATE_TIME,
        error: Some((ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT)),
        error_details: Some("dial timed out".into()),
    };
    *view.primary.lock().unwrap() = Some(failed.clone());
    assert_eq!(hub(&port, P::SC_PRIMARY_HUB_CONNECTION_STATUS), failed);
    assert_eq!(
        hub(&port, P::SC_FAILOVER_HUB_CONNECTION_STATUS),
        BACnetSCHubConnection::NEVER
    );
    assert!(direct(&port).is_empty());
    let accepted = connection("");
    let dialled = BACnetSCDirectConnection {
        connection_state: RowState::DISCONNECTED_WITH_ERRORS,
        disconnect_timestamp: WHEN,
        error: Some((ErrorClass::COMMUNICATION, ErrorCode::OTHER)),
        error_details: Some("WebSocket: Receive".into()),
        ..connection("wss://peer.example:4444/sc")
    };
    *view.connections.lock().unwrap() = vec![accepted.clone(), dialled.clone()];
    assert_eq!(direct(&port), [accepted, dialled]);
    // Neither is an array: an index is refused.
    for property in [
        P::SC_PRIMARY_HUB_CONNECTION_STATUS,
        P::SC_DIRECT_CONNECT_CONNECTION_STATUS,
    ] {
        assert!(
            port.read_property(property, Some(1)).is_err(),
            "{property:?}"
        );
    }
}

/// Whatever a link hands over, the port serves at most 32 records, no URI
/// that doesn't fit a row, details of at most 64 printable characters, and
/// no error on a record whose state has none.
#[test]
fn the_port_bounds_what_a_link_hands_it() {
    let view = Arc::new(View {
        direct: true,
        ..View::default()
    });
    let port = port_at_24(Some(view.clone()));
    let at_limit = format!("wss://{}", "a".repeat(MAX_URI_OCTETS - 6));
    let noisy = "\u{1b}[31mE\u{7}".repeat(1 << 14);
    let mut records = vec![
        connection(&at_limit),
        connection(&format!("{at_limit}a")),
        connection("wss://user:secret@peer.example/sc"),
        connection("wss://peer.example/\u{7f}"),
        BACnetSCDirectConnection {
            connection_state: RowState::FAILED_TO_CONNECT,
            error: Some((ErrorClass::COMMUNICATION, ErrorCode::OTHER)),
            error_details: Some(noisy.clone()),
            ..connection("wss://peer.example/sc")
        },
        // A connected record with an error, and details with none.
        BACnetSCDirectConnection {
            error: Some((ErrorClass::COMMUNICATION, ErrorCode::OTHER)),
            error_details: Some("left over".into()),
            ..connection("")
        },
    ];
    // A view's own host names: one a host can have, one too long and one
    // that is not printable.
    let named = |name: String| BACnetSCDirectConnection {
        peer_address: Some(BACnetHostNPort {
            host: bacnet_types::constructed::BACnetHostAddress::Name(name),
            port: 47808,
        }),
        ..connection("")
    };
    records.push(named("peer.example".into()));
    records.push(named("h".repeat(256)));
    records.push(named("peer\u{7}.example".into()));
    // As many as the port serves; a longer list is cut in
    // `a_cut_serves_every_live_connection_and_the_latest_others`.
    records.resize(
        MAX_DIRECT_CONNECTIONS_SERVED,
        connection(&"w".repeat(1 << 16)),
    );
    *view.connections.lock().unwrap() = records;
    let served = direct(&port);
    assert_eq!(served.len(), MAX_DIRECT_CONNECTIONS_SERVED);
    let uris: Vec<&str> = served.iter().map(|record| record.uri.as_str()).collect();
    assert_eq!(
        uris[..5],
        [at_limit.as_str(), "", "", "", "wss://peer.example/sc"]
    );
    assert!(uris[5..].iter().all(|uri| uri.is_empty()));
    let details = served[4].error_details.as_deref().unwrap();
    assert_eq!(details.chars().count(), MAX_ERROR_DETAILS);
    assert!(details.chars().all(|c| c.is_ascii_graphic() || c == ' '));
    assert_eq!((served[5].error, &served[5].error_details), (None, &None));
    let host = |index: usize| served[index].peer_address.as_ref();
    assert!(host(6).is_some());
    assert_eq!((host(7), host(8)), (None, None));
    // The records around them are all there.
    assert!(host(9).is_some());

    // The hub records are held to the same.
    *view.primary.lock().unwrap() = Some(BACnetSCHubConnection {
        connection_state: RowState::DISCONNECTED_WITH_ERRORS,
        connect_timestamp: WHEN,
        disconnect_timestamp: WHEN,
        error: Some((ErrorClass::COMMUNICATION, ErrorCode::OTHER)),
        error_details: Some(noisy),
    });
    let record = hub(&port, P::SC_PRIMARY_HUB_CONNECTION_STATUS);
    assert_eq!(
        record.error_details.unwrap().chars().count(),
        MAX_ERROR_DETAILS
    );
    *view.primary.lock().unwrap() = Some(BACnetSCHubConnection {
        connection_state: RowState::CONNECTED,
        connect_timestamp: WHEN,
        disconnect_timestamp: UNSPECIFIED_DATE_TIME,
        error: Some((ErrorClass::COMMUNICATION, ErrorCode::OTHER)),
        error_details: Some("left over".into()),
    });
    let record = hub(&port, P::SC_PRIMARY_HUB_CONNECTION_STATUS);
    assert_eq!((record.error, record.error_details), (None, None));
}

/// Below claim 24 the identifiers don't exist, and the rows with them.
#[test]
fn the_record_rows_are_unknown_below_24() {
    let view = Arc::new(View {
        direct: true,
        ..View::default()
    });
    let mut port = port_at_24(Some(view));
    port.claim_for_tests(ProtocolRevision::R23);
    for property in [
        P::SC_PRIMARY_HUB_CONNECTION_STATUS,
        P::SC_FAILOVER_HUB_CONNECTION_STATUS,
        P::SC_DIRECT_CONNECT_CONNECTION_STATUS,
    ] {
        let error = port.read_property(property, None).unwrap_err();
        assert!(error.to_string().contains("unknown-property"), "{error}");
    }
}

/// A list longer than the port serves is cut around the connections that
/// are up: each of them is served, wherever it stands, and the room left
/// goes to the last of the other records, all in the list's order.
#[test]
fn a_cut_serves_every_live_connection_and_the_latest_others() {
    let view = Arc::new(View {
        direct: true,
        ..View::default()
    });
    let port = port_at_24(Some(view.clone()));
    let ended = |n: usize| BACnetSCDirectConnection {
        connection_state: RowState::NOT_CONNECTED,
        ..connection(&format!("wss://ended.example/{n}"))
    };
    let live = |n: usize| connection(&format!("wss://live.example/{n}"));
    // Ended records from a churn of peers, with a few live ones among the
    // first of them and one at the very end.
    let mut records: Vec<_> = (0..3000).map(ended).collect();
    for n in [0, 10, 1500] {
        records[n] = live(n);
    }
    records.push(live(3000));
    *view.connections.lock().unwrap() = records;
    let served = direct(&port);
    assert_eq!(served.len(), MAX_DIRECT_CONNECTIONS_SERVED);
    let uris: Vec<&str> = served.iter().map(|record| record.uri.as_str()).collect();
    assert_eq!(
        uris[..4],
        [
            "wss://live.example/0",
            "wss://live.example/10",
            "wss://live.example/1500",
            "wss://ended.example/1980"
        ]
    );
    assert_eq!(
        uris[1022..],
        ["wss://ended.example/2999", "wss://live.example/3000"]
    );

    // More live than the port serves: the first of them, and no other.
    let mut records: Vec<_> = (0..2000).map(live).collect();
    records.insert(0, ended(0));
    records.push(ended(1));
    *view.connections.lock().unwrap() = records;
    let served = direct(&port);
    assert_eq!(served.len(), MAX_DIRECT_CONNECTIONS_SERVED);
    assert!(
        served
            .iter()
            .all(|r| r.connection_state == RowState::CONNECTED)
    );
    assert_eq!(served[0].uri, "wss://live.example/0");
}
