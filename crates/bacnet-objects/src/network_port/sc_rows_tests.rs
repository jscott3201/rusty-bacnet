//! The BACnet/SC port's rows by claim and kind (#2852): Addendum
//! 135-2020cc's Table 12-71.8 rows from claim 24 and the common rows below
//! it, the claim round trip, the refusal of claim 24, the live view and the
//! bounds on what a row shows.
//!
//! Until the port takes claim 24 the rows at 24 are reached by telling the
//! port the claim past its refusal (`claim_for_tests`, design note §4.3).

use super::*;
use crate::property_metadata::{PropertyConformance as Code, PropertyPresenceCondition as C};
use crate::traits::ClaimToken;
use bacnet_types::enums::{PropertyIdentifier as P, ScHubConnectorState as State};
use bacnet_types::sc_port::{ScPortSettings, ScPortStatus};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const VMAC: [u8; 6] = [2; 6];

/// A link's view a test steers.
struct View {
    state: Mutex<State>,
    vmac: Mutex<Option<[u8; 6]>>,
    settings: ScPortSettings,
}

impl View {
    fn new(settings: ScPortSettings) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State::CONNECTED_TO_PRIMARY),
            vmac: Mutex::new(Some(VMAC)),
            settings,
        })
    }
}

impl ScPortStatus for View {
    fn hub_connector_state(&self) -> State {
        *self.state.lock().unwrap()
    }
    fn vmac(&self) -> Option<[u8; 6]> {
        *self.vmac.lock().unwrap()
    }
    fn settings(&self) -> Option<ScPortSettings> {
        Some(self.settings.clone())
    }
}

/// What the port's link can do with direct connections.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    NodeOnly,
    Initiates,
    Accepts,
    Both,
}

const KINDS: [Kind; 4] = [Kind::NodeOnly, Kind::Initiates, Kind::Accepts, Kind::Both];

fn initiates(kind: Kind) -> bool {
    matches!(kind, Kind::Initiates | Kind::Both)
}

fn accepts(kind: Kind) -> bool {
    matches!(kind, Kind::Accepts | Kind::Both)
}

fn settings(kind: Kind) -> ScPortSettings {
    let mut settings = ScPortSettings::default();
    settings.primary_hub_uri = "wss://hub.example:4443".into();
    settings.failover_hub_uri = "wss://failover.example:4443".into();
    settings.direct_initiate = initiates(kind);
    settings.direct_accept_uris = accepts(kind).then(|| vec!["wss://node.example:4444".into()]);
    settings
}

/// An SC port of `kind` lent a view, told `claimed`.
fn port(kind: Kind, claimed: ProtocolRevision) -> (NetworkPortObject, Arc<View>) {
    let view = View::new(settings(kind));
    let mut port = NetworkPortObject::new_sc(2, "port-2", 7, VMAC, 1476).unwrap();
    port.lend_sc_status_internal(Some(view.clone()));
    port.claim_for_tests(claimed);
    (port, view)
}

/// The oracle: Table 12-71.8's rows for an SC port of `kind` from claim
/// 24, as `(property, required, condition)`; the common application rows
/// below 24, where the SC identifiers don't exist yet.
fn expected(kind: Kind, claimed: ProtocolRevision) -> Vec<(P, bool, Option<C>)> {
    let at_24 = claimed >= ProtocolRevision::R24;
    // Table 12-71.8 makes these required of an SC port; below 24 they keep
    // the base table's optional code and footnote.
    let sc_required = |property, condition| {
        if at_24 {
            (property, true, None)
        } else {
            (property, false, Some(condition))
        }
    };
    let mut rows = vec![
        (P::OBJECT_IDENTIFIER, true, None),
        (P::OBJECT_NAME, true, None),
        (P::DESCRIPTION, false, None),
        (P::OBJECT_TYPE, true, None),
        (P::STATUS_FLAGS, true, None),
        (P::OUT_OF_SERVICE, true, None),
        (P::RELIABILITY, true, None),
        (P::NETWORK_TYPE, true, None),
        (P::PROTOCOL_LEVEL, true, None),
        sc_required(P::NETWORK_NUMBER, C::ApplicationProtocolLevel),
        sc_required(P::NETWORK_NUMBER_QUALITY, C::ApplicationProtocolLevel),
        sc_required(P::MAC_ADDRESS, C::NotPointToPoint),
        sc_required(P::APDU_LENGTH, C::ApplicationProtocolLevel),
        (P::LINK_SPEED, true, None),
        (P::CHANGES_PENDING, true, None),
        (P::PROPERTY_LIST, true, None),
    ];
    if !at_24 {
        return rows;
    }
    for property in [
        P::MAX_BVLC_LENGTH_ACCEPTED,
        P::MAX_NPDU_LENGTH_ACCEPTED,
        P::SC_PRIMARY_HUB_URI,
        P::SC_FAILOVER_HUB_URI,
        P::SC_MINIMUM_RECONNECT_TIME,
        P::SC_MAXIMUM_RECONNECT_TIME,
        P::SC_CONNECT_WAIT_TIMEOUT,
        P::SC_DISCONNECT_WAIT_TIMEOUT,
        P::SC_HEARTBEAT_TIMEOUT,
        P::SC_HUB_CONNECTOR_STATE,
    ] {
        rows.push((property, true, None));
    }
    // The table leaves the two hub connection records optional.
    rows.push((P::SC_PRIMARY_HUB_CONNECTION_STATUS, false, None));
    rows.push((P::SC_FAILOVER_HUB_CONNECTION_STATUS, false, None));
    for property in [
        P::OPERATIONAL_CERTIFICATE_FILE,
        P::ISSUER_CERTIFICATE_FILES,
        P::CERTIFICATE_SIGNING_REQUEST_FILE,
    ] {
        rows.push((property, true, None));
    }
    // Footnote 4.
    if initiates(kind) {
        rows.push((
            P::SC_DIRECT_CONNECT_INITIATE_ENABLE,
            false,
            Some(C::ScDirectInitiate),
        ));
    }
    // Footnote 5.
    if accepts(kind) {
        rows.push((
            P::SC_DIRECT_CONNECT_ACCEPT_ENABLE,
            false,
            Some(C::ScDirectAccept),
        ));
        rows.push((
            P::SC_DIRECT_CONNECT_ACCEPT_URIS,
            false,
            Some(C::ScDirectAccept),
        ));
    }
    // Footnote 7.
    if initiates(kind) || accepts(kind) {
        rows.push((
            P::SC_DIRECT_CONNECT_CONNECTION_STATUS,
            false,
            Some(C::ScDirectConnect),
        ));
    }
    // Footnote 8: a port that accepts direct connections (one with a hub
    // is in `sc_hub_rows_tests`).
    if accepts(kind) {
        rows.push((
            P::SC_FAILED_CONNECTION_REQUESTS,
            false,
            Some(C::ScFailedRequests),
        ));
    }
    rows
}

/// The rows, their codes, the Property_List and each row's read, for every
/// kind at claims 22, 23 and 24, and the Network_Type each claim gives.
#[test]
fn the_rows_follow_the_claim_and_the_kind() {
    for &claimed in ProtocolRevision::LADDER {
        for kind in KINDS {
            let (port, _) = port(kind, claimed);
            let rows: Vec<_> = port
                .property_metadata()
                .iter()
                .map(|row| {
                    (
                        row.property_identifier,
                        row.conformance == Code::RequiredRead,
                        row.presence_condition,
                    )
                })
                .collect();
            assert_eq!(rows, expected(kind, claimed), "{claimed} {kind:?}");
            let listed = port.read_property(P::PROPERTY_LIST, None).unwrap();
            let PropertyValue::List(listed) = listed else {
                panic!("Property_List is an array");
            };
            let wanted: Vec<_> = crate::property_metadata::property_list(&port.property_metadata())
                .map(|property| PropertyValue::Enumerated(property.to_raw()))
                .collect();
            assert_eq!(listed, wanted, "{claimed} {kind:?}");
            for (property, _, _) in expected(kind, claimed) {
                port.read_property(property, None)
                    .unwrap_or_else(|e| panic!("{claimed} {kind:?} {property:?}: {e}"));
            }
            // A row the claim or the kind leaves out reads as unknown.
            for property in [
                P::SC_HUB_CONNECTOR_STATE,
                P::SC_DIRECT_CONNECT_INITIATE_ENABLE,
                P::SC_DIRECT_CONNECT_ACCEPT_URIS,
                P::SC_HUB_FUNCTION_ENABLE,
                P::SC_PRIMARY_HUB_CONNECTION_STATUS,
                P::SC_DIRECT_CONNECT_CONNECTION_STATUS,
                P::SC_HUB_FUNCTION_CONNECTION_STATUS,
                P::SC_FAILED_CONNECTION_REQUESTS,
            ] {
                let listed = expected(kind, claimed).iter().any(|row| row.0 == property);
                assert_eq!(
                    port.read_property(property, None).is_ok(),
                    listed,
                    "{claimed} {kind:?} {property:?}"
                );
            }
            let network_type = if claimed >= ProtocolRevision::R24 {
                NetworkType::SECURE_CONNECT
            } else {
                SC_PROPRIETARY_NETWORK_TYPE
            };
            assert_eq!(
                port.read_property(P::NETWORK_TYPE, None).unwrap(),
                PropertyValue::Enumerated(network_type.to_raw())
            );
        }
    }
}

/// What the rows at 24 read: the settings copied at publication, the
/// connector state live, and the default certificate File instances.
#[test]
fn the_rows_at_24_read_the_link() {
    let (port, view) = port(Kind::Both, ProtocolRevision::R24);
    let read = |property| port.read_property(property, None).unwrap();
    let text = |value: &str| PropertyValue::CharacterString(value.into());
    let file = |instance| {
        PropertyValue::ObjectIdentifier(ObjectIdentifier::new(ObjectType::FILE, instance).unwrap())
    };
    assert_eq!(
        read(P::MAX_BVLC_LENGTH_ACCEPTED),
        PropertyValue::Unsigned(5705)
    );
    assert_eq!(
        read(P::MAX_NPDU_LENGTH_ACCEPTED),
        PropertyValue::Unsigned(1478)
    );
    assert_eq!(read(P::SC_PRIMARY_HUB_URI), text("wss://hub.example:4443"));
    assert_eq!(
        read(P::SC_FAILOVER_HUB_URI),
        text("wss://failover.example:4443")
    );
    assert_eq!(
        read(P::SC_MINIMUM_RECONNECT_TIME),
        PropertyValue::Unsigned(10)
    );
    assert_eq!(
        read(P::SC_MAXIMUM_RECONNECT_TIME),
        PropertyValue::Unsigned(600)
    );
    assert_eq!(
        read(P::SC_CONNECT_WAIT_TIMEOUT),
        PropertyValue::Unsigned(10)
    );
    assert_eq!(
        read(P::SC_DISCONNECT_WAIT_TIMEOUT),
        PropertyValue::Unsigned(1)
    );
    assert_eq!(read(P::SC_HEARTBEAT_TIMEOUT), PropertyValue::Unsigned(30));
    assert_eq!(
        read(P::SC_DIRECT_CONNECT_INITIATE_ENABLE),
        PropertyValue::Boolean(true)
    );
    assert_eq!(
        read(P::SC_DIRECT_CONNECT_ACCEPT_ENABLE),
        PropertyValue::Boolean(true)
    );
    assert_eq!(
        read(P::SC_DIRECT_CONNECT_ACCEPT_URIS),
        PropertyValue::List(vec![text("wss://node.example:4444")])
    );
    assert_eq!(read(P::OPERATIONAL_CERTIFICATE_FILE), file(4_194_299));
    assert_eq!(
        read(P::ISSUER_CERTIFICATE_FILES),
        PropertyValue::List(vec![file(4_194_300), file(4_194_301)])
    );
    assert_eq!(
        port.read_property(P::ISSUER_CERTIFICATE_FILES, Some(0))
            .unwrap(),
        PropertyValue::Unsigned(2)
    );
    assert_eq!(
        port.read_property(P::ISSUER_CERTIFICATE_FILES, Some(2))
            .unwrap(),
        file(4_194_301)
    );
    assert!(
        port.read_property(P::ISSUER_CERTIFICATE_FILES, Some(3))
            .is_err()
    );
    assert_eq!(read(P::CERTIFICATE_SIGNING_REQUEST_FILE), file(4_194_302));
    // The connector state is read live.
    let state = |port: &NetworkPortObject| port.read_property(P::SC_HUB_CONNECTOR_STATE, None);
    assert_eq!(
        state(&port).unwrap(),
        PropertyValue::Enumerated(State::CONNECTED_TO_PRIMARY.to_raw())
    );
    *view.state.lock().unwrap() = State::CONNECTED_TO_FAILOVER;
    assert_eq!(
        state(&port).unwrap(),
        PropertyValue::Enumerated(State::CONNECTED_TO_FAILOVER.to_raw())
    );
    // Every row is read-only until the writable phase.
    let mut port = port;
    for property in [P::SC_PRIMARY_HUB_URI, P::SC_DIRECT_CONNECT_ACCEPT_ENABLE] {
        let error = port
            .write_property(property, None, PropertyValue::Boolean(false), None)
            .unwrap_err();
        assert!(error.to_string().contains("write-access-denied"), "{error}");
    }
}

/// A port with no view lent reads the defaults and no hub connection.
#[test]
fn a_port_with_no_link_reads_the_defaults() {
    let mut port = NetworkPortObject::new_sc(2, "port-2", 7, VMAC, 1476).unwrap();
    port.claim_for_tests(ProtocolRevision::R24);
    assert_eq!(
        port.read_property(P::SC_HUB_CONNECTOR_STATE, None).unwrap(),
        PropertyValue::Enumerated(State::NO_HUB_CONNECTION.to_raw())
    );
    assert_eq!(
        port.read_property(P::SC_PRIMARY_HUB_URI, None).unwrap(),
        PropertyValue::CharacterString(String::new())
    );
    assert!(
        port.read_property(P::SC_DIRECT_CONNECT_INITIATE_ENABLE, None)
            .is_err()
    );
}

/// The claim moves the rows both ways and the port keeps nothing of the
/// claim it left.
#[test]
fn the_rows_go_and_come_back_with_the_claim() {
    let (mut port, _) = port(Kind::Both, ProtocolRevision::R23);
    let token = ClaimToken::new();
    let rows = |port: &NetworkPortObject| port.property_metadata().len();
    assert_eq!(
        rows(&port),
        expected(Kind::Both, ProtocolRevision::R23).len()
    );
    port.claim_for_tests(ProtocolRevision::R24);
    assert_eq!(
        rows(&port),
        expected(Kind::Both, ProtocolRevision::R24).len()
    );
    port.tell_claim(ProtocolRevision::R23, &token).unwrap();
    assert_eq!(
        rows(&port),
        expected(Kind::Both, ProtocolRevision::R23).len()
    );
    assert!(port.read_property(P::SC_HUB_CONNECTOR_STATE, None).is_err());
    port.claim_for_tests(ProtocolRevision::R24);
    assert_eq!(
        port.read_property(P::SC_PRIMARY_HUB_URI, None).unwrap(),
        PropertyValue::CharacterString("wss://hub.example:4443".into())
    );
}

/// The port refuses claim 24 itself, with the error a BACnet/SC link
/// gets, both when asked and when told; claims 22 and 23 it takes.
#[test]
fn the_port_refuses_claim_24() {
    let (mut port, _) = port(Kind::NodeOnly, ProtocolRevision::R23);
    let token = ClaimToken::new();
    for &claimed in ProtocolRevision::LADDER {
        let refused = claimed >= ProtocolRevision::R24;
        assert_eq!(port.check_claim(claimed).is_err(), refused, "{claimed}");
        assert_eq!(
            port.tell_claim(claimed, &token).is_err(),
            refused,
            "{claimed}"
        );
        if refused {
            assert_eq!(
                port.check_claim(claimed).unwrap_err(),
                claimed
                    .check_data_link(bacnet_types::data_link::DataLink::Sc)
                    .unwrap_err()
            );
        }
    }
    // A refused claim is not taken: the port still reads its type below 24.
    assert_eq!(
        port.read_property(P::NETWORK_TYPE, None).unwrap(),
        PropertyValue::Enumerated(SC_PROPRIETARY_NETWORK_TYPE.to_raw())
    );
    // No other port refuses a claim.
    let bip = NetworkPortObject::new_bip(1, "bip", BipPortConfig::default()).unwrap();
    assert!(bip.check_claim(ProtocolRevision::R24).is_ok());
}

/// MAC_Address is the VMAC the link's connection used, at every claim, and
/// the configured one before the link has one.
#[test]
fn the_mac_address_is_the_link_s_vmac() {
    for &claimed in ProtocolRevision::LADDER {
        let (port, view) = port(Kind::NodeOnly, claimed);
        let mac = |port: &NetworkPortObject| port.read_property(P::MAC_ADDRESS, None).unwrap();
        assert_eq!(mac(&port), PropertyValue::OctetString(VMAC.to_vec()));
        *view.vmac.lock().unwrap() = Some([0x92; 6]);
        assert_eq!(mac(&port), PropertyValue::OctetString(vec![0x92; 6]));
        *view.vmac.lock().unwrap() = None;
        assert_eq!(mac(&port), PropertyValue::OctetString(VMAC.to_vec()));
    }
}

/// A URI a row can't show (too long, not printable ASCII, or carrying user
/// information) shows empty, and no more than 16 accept URIs show.
#[test]
fn a_uri_a_row_cannot_show_shows_empty() {
    let long = format!("wss://{}.example", "h".repeat(256));
    for bad in [
        long.as_str(),
        "wss://hub example",
        "wss://hub\u{7f}",
        "wss://ü.example",
        "wss://user:secret@hub.example",
    ] {
        let mut settings = settings(Kind::Accepts);
        settings.primary_hub_uri = bad.into();
        settings.failover_hub_uri = bad.into();
        settings.direct_accept_uris = Some(vec![bad.into(), "wss://ok.example".into()]);
        let mut port = NetworkPortObject::new_sc(2, "port-2", 7, VMAC, 1476).unwrap();
        port.lend_sc_status_internal(Some(View::new(settings)));
        port.claim_for_tests(ProtocolRevision::R24);
        let empty = PropertyValue::CharacterString(String::new());
        assert_eq!(
            port.read_property(P::SC_PRIMARY_HUB_URI, None).unwrap(),
            empty,
            "{bad}"
        );
        assert_eq!(
            port.read_property(P::SC_FAILOVER_HUB_URI, None).unwrap(),
            empty,
            "{bad}"
        );
        assert_eq!(
            port.read_property(P::SC_DIRECT_CONNECT_ACCEPT_URIS, None)
                .unwrap(),
            PropertyValue::List(vec![
                empty.clone(),
                PropertyValue::CharacterString("wss://ok.example".into())
            ]),
            "{bad}"
        );
    }
    let mut settings = settings(Kind::Accepts);
    settings.direct_accept_uris = Some((0..20).map(|n| format!("wss://n{n}.example")).collect());
    let mut port = NetworkPortObject::new_sc(2, "port-2", 7, VMAC, 1476).unwrap();
    port.lend_sc_status_internal(Some(View::new(settings)));
    port.claim_for_tests(ProtocolRevision::R24);
    assert_eq!(
        port.read_property(P::SC_DIRECT_CONNECT_ACCEPT_URIS, Some(0))
            .unwrap(),
        PropertyValue::Unsigned(16)
    );
}

/// A timer with part of a second reads as the next whole second.
#[test]
fn a_part_of_a_second_reads_as_a_whole_one() {
    let mut settings = settings(Kind::NodeOnly);
    settings.connect_wait = Duration::from_millis(2_500);
    let mut port = NetworkPortObject::new_sc(2, "port-2", 7, VMAC, 1476).unwrap();
    port.lend_sc_status_internal(Some(View::new(settings)));
    port.claim_for_tests(ProtocolRevision::R24);
    assert_eq!(
        port.read_property(P::SC_CONNECT_WAIT_TIMEOUT, None)
            .unwrap(),
        PropertyValue::Unsigned(3)
    );
}
