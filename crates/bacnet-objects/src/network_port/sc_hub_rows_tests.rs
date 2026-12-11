//! The hub function rows of a BACnet/SC port (#2852) and its failed
//! connection requests: which ports serve them, what they read from a
//! lent hub and from the link's listener, and the bounds the port applies
//! to whatever either hands it.
//!
//! The rows are reached at claim 24 past the port's refusal
//! (`claim_for_tests`, design note §4.3).

use super::*;
use crate::property_metadata::{
    PropertyConformance as Code, PropertyPresenceCondition as C, PropertyWriteCapability,
};
use bacnet_encoding::constructed::sc_port::{
    decode_sc_failed_connection_request, decode_sc_hub_function_connection,
};
use bacnet_types::constructed::{
    BACnetHostAddress, BACnetHostNPort, BACnetSCFailedConnectionRequest,
    BACnetSCHubFunctionConnection, UNSPECIFIED_DATE_TIME,
};
use bacnet_types::enums::{
    ErrorClass, ErrorCode, PropertyIdentifier as P, ScConnectionState as RowState,
    ScHubConnectorState,
};
use bacnet_types::sc_port::{
    MAX_ERROR_DETAILS, MAX_FAILED_REQUESTS_SERVED, MAX_HUB_FUNCTION_CONNECTIONS_SERVED,
    ScHubFunctionStatus, ScPortSettings, ScPortStatus,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const VMAC: [u8; 6] = [2; 6];
const HUB_ROWS: [P; 3] = [
    P::SC_HUB_FUNCTION_ENABLE,
    P::SC_HUB_FUNCTION_ACCEPT_URIS,
    P::SC_HUB_FUNCTION_CONNECTION_STATUS,
];

/// A hub's view whose records a test sets, with no bound of its own.
#[derive(Default)]
struct Hub {
    enabled: AtomicBool,
    connections: Mutex<Vec<BACnetSCHubFunctionConnection>>,
    failed: Mutex<Vec<BACnetSCFailedConnectionRequest>>,
}

impl ScHubFunctionStatus for Hub {
    fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }
    fn connections(&self) -> Vec<BACnetSCHubFunctionConnection> {
        self.connections.lock().unwrap().clone()
    }
    fn failed_requests(&self) -> Vec<BACnetSCFailedConnectionRequest> {
        self.failed.lock().unwrap().clone()
    }
}

/// A link's view that accepts direct connections or does not, with the
/// failed requests a test sets.
#[derive(Default)]
struct Link {
    accepts: bool,
    failed: Mutex<Vec<BACnetSCFailedConnectionRequest>>,
}

impl ScPortStatus for Link {
    fn hub_connector_state(&self) -> ScHubConnectorState {
        ScHubConnectorState::NO_HUB_CONNECTION
    }
    fn vmac(&self) -> Option<[u8; 6]> {
        Some(VMAC)
    }
    fn settings(&self) -> Option<ScPortSettings> {
        let mut settings = ScPortSettings::default();
        settings.direct_accept_uris = self.accepts.then(Vec::new);
        Some(settings)
    }
    fn failed_requests(&self) -> Vec<BACnetSCFailedConnectionRequest> {
        self.failed.lock().unwrap().clone()
    }
}

fn lent(hub: &Arc<Hub>) -> ScHubFunction {
    ScHubFunction::new(hub.clone()).with_accept_uris(["wss://hub.example:4443"])
}

/// An SC port at claim 24 with `hub` lent or none, on a link that accepts
/// direct connections or does not.
fn port(hub: Option<&Arc<Hub>>, accepts: bool) -> (NetworkPortObject, Arc<Link>) {
    let profile = ScPortProfile {
        hub_function: hub.map(lent),
        ..ScPortProfile::default()
    };
    let link = Arc::new(Link {
        accepts,
        ..Link::default()
    });
    let mut port =
        NetworkPortObject::new_sc_with_profile(2, "port-2", 7, VMAC, 1476, profile).unwrap();
    port.lend_sc_status_internal(Some(link.clone()));
    port.claim_for_tests(ProtocolRevision::R24);
    (port, link)
}

fn list<R>(
    port: &NetworkPortObject,
    property: P,
    decode: impl Fn(&[u8], usize) -> Result<(R, usize), Error>,
) -> Vec<R> {
    let PropertyValue::List(elements) = port.read_property(property, None).unwrap() else {
        panic!("{property:?} is a list");
    };
    elements
        .into_iter()
        .map(|element| {
            let PropertyValue::ApplicationData(octets) = element else {
                panic!("each record is one constructed value");
            };
            let (record, end) = decode(&octets, 0).unwrap();
            assert_eq!(end, octets.len());
            record
        })
        .collect()
}

fn connections(port: &NetworkPortObject) -> Vec<BACnetSCHubFunctionConnection> {
    list(
        port,
        P::SC_HUB_FUNCTION_CONNECTION_STATUS,
        decode_sc_hub_function_connection,
    )
}

fn failed(port: &NetworkPortObject) -> Vec<BACnetSCFailedConnectionRequest> {
    list(
        port,
        P::SC_FAILED_CONNECTION_REQUESTS,
        decode_sc_failed_connection_request,
    )
}

fn address(host: u16) -> BACnetHostNPort {
    BACnetHostNPort::from_socket_addr(std::net::SocketAddr::from(([192, 0, 2, 9], host)))
}

fn connection(id: u16, state: RowState) -> BACnetSCHubFunctionConnection {
    BACnetSCHubFunctionConnection {
        connection_state: state,
        connect_timestamp: UNSPECIFIED_DATE_TIME,
        disconnect_timestamp: UNSPECIFIED_DATE_TIME,
        peer_address: address(id),
        peer_vmac: [9; 6],
        peer_uuid: [8; 16],
        error: None,
        error_details: None,
    }
}

fn request(id: u16) -> BACnetSCFailedConnectionRequest {
    BACnetSCFailedConnectionRequest {
        timestamp: UNSPECIFIED_DATE_TIME,
        peer_address: address(id),
        peer_vmac: None,
        peer_uuid: None,
        error: (ErrorClass::COMMUNICATION, ErrorCode::TLS_ERROR),
        error_details: Some("TLS handshake failed".into()),
    }
}

/// The hub function rows are a port's with a lent hub and no other's
/// (footnote 2); the failed requests are a port's with a hub or a direct
/// listener (footnote 8). Each is optional with its footnote, read-only,
/// in the Property_List exactly when served, and unknown when not.
#[test]
fn the_rows_follow_the_lent_hub_and_the_listener() {
    let hub = Arc::new(Hub::default());
    for (with_hub, accepts) in [(false, false), (false, true), (true, false), (true, true)] {
        let (port, _) = port(with_hub.then_some(&hub), accepts);
        assert_eq!(port.sc_hub_lent(), with_hub);
        let rows = port.property_metadata();
        let listed = port.read_property(P::PROPERTY_LIST, None).unwrap();
        let PropertyValue::List(listed) = listed else {
            panic!("Property_List is an array");
        };
        let serves = |property: P, wanted: bool, condition: C| {
            let row = rows.iter().find(|row| row.property_identifier == property);
            assert_eq!(row.is_some(), wanted, "{with_hub} {accepts} {property:?}");
            if let Some(row) = row {
                assert_eq!(row.conformance, Code::Optional);
                assert_eq!(row.presence_condition, Some(condition));
                assert_eq!(row.write_capability, PropertyWriteCapability::ReadOnly);
            }
            assert_eq!(
                listed.contains(&PropertyValue::Enumerated(property.to_raw())),
                wanted
            );
            assert_eq!(port.read_property(property, None).is_ok(), wanted);
        };
        for property in HUB_ROWS {
            serves(property, with_hub, C::ScHubFunction);
        }
        serves(
            P::SC_FAILED_CONNECTION_REQUESTS,
            with_hub || accepts,
            C::ScFailedRequests,
        );
        // The binding rows are optional and not served.
        for property in [P::SC_HUB_FUNCTION_BINDING, P::SC_DIRECT_CONNECT_BINDING] {
            assert!(port.read_property(property, None).is_err());
        }
    }
    // Below claim 24 the identifiers don't exist, hub or no hub.
    let (mut port, _) = port(Some(&hub), true);
    port.claim_for_tests(ProtocolRevision::R23);
    for property in HUB_ROWS
        .into_iter()
        .chain([P::SC_FAILED_CONNECTION_REQUESTS])
    {
        assert!(port.read_property(property, None).is_err(), "{property:?}");
    }
}

/// The enable row reads the hub live; the accept URIs are the profile's,
/// as an array; the connection records are the hub's.
#[test]
fn the_rows_read_the_lent_hub() {
    let hub = Arc::new(Hub::default());
    let (port, _) = port(Some(&hub), false);
    let enable = |port: &NetworkPortObject| port.read_property(P::SC_HUB_FUNCTION_ENABLE, None);
    assert_eq!(enable(&port).unwrap(), PropertyValue::Boolean(false));
    hub.enabled.store(true, Ordering::Relaxed);
    assert_eq!(enable(&port).unwrap(), PropertyValue::Boolean(true));

    let uris = |index| port.read_property(P::SC_HUB_FUNCTION_ACCEPT_URIS, index);
    let uri = PropertyValue::CharacterString("wss://hub.example:4443".into());
    assert_eq!(uris(None).unwrap(), PropertyValue::List(vec![uri.clone()]));
    assert_eq!(uris(Some(0)).unwrap(), PropertyValue::Unsigned(1));
    assert_eq!(uris(Some(1)).unwrap(), uri);
    assert!(uris(Some(2)).is_err());

    assert!(connections(&port).is_empty());
    assert!(failed(&port).is_empty());
    let mut ended = connection(2, RowState::DISCONNECTED_WITH_ERRORS);
    ended.error = Some((ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT));
    ended.error_details = Some("no Heartbeat-ACK in time".into());
    let records = vec![connection(1, RowState::CONNECTED), ended];
    *hub.connections.lock().unwrap() = records.clone();
    assert_eq!(connections(&port), records);

    // Every row refuses a write.
    let mut port = port;
    for property in HUB_ROWS
        .into_iter()
        .chain([P::SC_FAILED_CONNECTION_REQUESTS])
    {
        let refused = port.write_property(property, None, PropertyValue::Boolean(false), None);
        assert!(refused.is_err(), "{property:?}");
    }
    assert_eq!(enable(&port).unwrap(), PropertyValue::Boolean(true));
}

/// A profile's accept URIs are checked as a row's are: no more than 16,
/// each one a row can show.
#[test]
fn a_profile_refuses_accept_uris_a_row_cannot_show() {
    let hub = || ScHubFunction::new(Arc::new(Hub::default()));
    let refused = |hub: ScHubFunction| {
        let profile = ScPortProfile::default().with_hub_function(hub);
        assert!(profile.check().is_err());
        NetworkPortObject::new_sc_with_profile(2, "port-2", 7, VMAC, 1476, profile).is_err()
    };
    assert!(refused(
        hub().with_accept_uris(["wss://user:secret@hub.example"])
    ));
    assert!(refused(
        hub().with_accept_uris(["wss://hub.example/\u{e9}"])
    ));
    assert!(refused(
        hub().with_accept_uris([format!("wss://{}", "a".repeat(260))])
    ));
    assert!(refused(hub().with_accept_uris(
        (0..17).map(|n| format!("wss://hub-{n}.example"))
    )));
    let most = hub().with_accept_uris((0..16).map(|n| format!("wss://hub-{n}.example")));
    assert!(
        ScPortProfile::default()
            .with_hub_function(most)
            .check()
            .is_ok()
    );
    // Two profiles are equal when they lend the same hub with the same URIs.
    let one = Arc::new(Hub::default());
    assert_eq!(lent(&one), lent(&one));
    assert_ne!(lent(&one), lent(&Arc::new(Hub::default())));
    assert_ne!(lent(&one), ScHubFunction::new(one.clone()));
    assert!(!format!("{:?}", lent(&one)).is_empty());
}

/// A view that hands over more connection records than a port serves is
/// cut to the bound, the live ones kept; one that hands over a state an
/// accepted connection can't have, or text of its own, is not passed on.
#[test]
fn the_port_bounds_what_a_hub_hands_it() {
    let hub = Arc::new(Hub::default());
    let (port, _) = port(Some(&hub), false);
    let most = MAX_HUB_FUNCTION_CONNECTIONS_SERVED;
    let mut records: Vec<_> = (0..most as u16 + 500)
        .map(|id| connection(id, RowState::NOT_CONNECTED))
        .collect();
    // Two live records where a cut from the front would lose them.
    records[0].connection_state = RowState::CONNECTED;
    records[3].connection_state = RowState::CONNECTED;
    *hub.connections.lock().unwrap() = records;
    let served = connections(&port);
    assert_eq!(served.len(), most);
    assert_eq!(served[0].peer_address, address(0));
    assert_eq!(served[1].peer_address, address(3));
    // Of the others, the last.
    assert_eq!(served[2].peer_address, address(502));
    assert_eq!(served[most - 1].peer_address, address(most as u16 + 499));

    // More connected than a port serves, as a hub configured for more
    // clients holds: the first of the list, the longest connected, and
    // none that ended.
    let mut records: Vec<_> = (0..most as u16 + 500)
        .map(|id| connection(id, RowState::CONNECTED))
        .collect();
    records.insert(7, connection(9_999, RowState::NOT_CONNECTED));
    *hub.connections.lock().unwrap() = records;
    let served = connections(&port);
    assert_eq!(served.len(), most);
    assert!(
        served
            .iter()
            .all(|r| r.connection_state == RowState::CONNECTED)
    );
    assert_eq!(served[0].peer_address, address(0));
    assert_eq!(served[most - 1].peer_address, address(most as u16 - 1));

    let mut wordy = connection(1, RowState::DISCONNECTED_WITH_ERRORS);
    wordy.error = Some((ErrorClass::COMMUNICATION, ErrorCode::OTHER));
    wordy.error_details = Some(format!("caf\u{e9}\n{}", "x".repeat(500)));
    let mut stray = connection(2, RowState::CONNECTED);
    stray.error = Some((ErrorClass::COMMUNICATION, ErrorCode::OTHER));
    stray.error_details = Some("up".into());
    let mut named = connection(3, RowState::CONNECTED);
    named.peer_address.host = BACnetHostAddress::Name("h".repeat(300));
    let failed_to = connection(4, RowState::FAILED_TO_CONNECT);
    *hub.connections.lock().unwrap() = vec![wordy, stray, named, failed_to];
    let served = connections(&port);
    assert_eq!(served.len(), 2, "{served:?}");
    // A record that is up shows no error, whatever the view says.
    assert_eq!(served[1].peer_address, address(2));
    assert_eq!((served[1].error, &served[1].error_details), (None, &None));
    let details = served[0].error_details.as_deref().unwrap();
    assert_eq!(details.len(), MAX_ERROR_DETAILS);
    assert!(details.starts_with("cafxxx"));
}

/// The failed requests are the hub's, then the listener's; a flood from
/// either view is cut to the last of each, and text of a view's own is
/// cut to printable ASCII within the bound.
#[test]
fn the_failed_requests_are_the_hubs_then_the_listeners_and_bounded() {
    let hub = Arc::new(Hub::default());
    let (port, link) = port(Some(&hub), true);
    *hub.failed.lock().unwrap() = vec![request(1), request(2)];
    *link.failed.lock().unwrap() = vec![request(3)];
    let served = failed(&port);
    assert_eq!(served, [request(1), request(2), request(3)]);

    let each = MAX_FAILED_REQUESTS_SERVED / 2;
    *hub.failed.lock().unwrap() = (0..10_000).map(request).collect();
    *link.failed.lock().unwrap() = (20_000..30_000).map(request).collect();
    let served = failed(&port);
    assert_eq!(served.len(), MAX_FAILED_REQUESTS_SERVED);
    assert_eq!(served[0].peer_address, address(10_000 - each as u16));
    assert_eq!(served[each - 1].peer_address, address(9_999));
    assert_eq!(served[each].peer_address, address(30_000 - each as u16));
    assert_eq!(served[2 * each - 1].peer_address, address(29_999));

    let mut wordy = request(1);
    wordy.error_details = Some(format!("\u{1b}[31mcaf\u{e9}{}", "x".repeat(500)));
    let mut named = request(2);
    named.peer_address.host = BACnetHostAddress::Name("bad name".into());
    *hub.failed.lock().unwrap() = vec![wordy, named];
    *link.failed.lock().unwrap() = Vec::new();
    let served = failed(&port);
    assert_eq!(served.len(), 1);
    let details = served[0].error_details.as_deref().unwrap();
    assert_eq!(details.len(), MAX_ERROR_DETAILS);
    assert!(details.starts_with("[31mcafxxx"), "{details}");
}

/// A port with only a direct listener serves the listener's failed
/// requests, and one with only a hub the hub's.
#[test]
fn each_source_alone_serves_its_own_failed_requests() {
    let (port_a, link) = port(None, true);
    *link.failed.lock().unwrap() = vec![request(5)];
    assert_eq!(failed(&port_a), [request(5)]);

    let hub = Arc::new(Hub::default());
    let (port_b, link) = port(Some(&hub), false);
    *hub.failed.lock().unwrap() = vec![request(6)];
    // A link that accepts nothing has nothing to report, whatever it says.
    *link.failed.lock().unwrap() = vec![request(7)];
    assert_eq!(failed(&port_b), [request(6)]);
}
