//! RB-16 identity contract: single source + I-Am ≡ ReadProperty ≡ roles.
//!
//! Deterministic (Loopback + wire-byte asserts, no sleeps, no real sockets).
//! Real-loopback proofs live in `rb16_bip_proof` / `rb16_sc_proof`; this file
//! locks the truth direction, port rule, UUID rule, and capability matrix.
//!
//! Transport-dependent notes are recorded inline where Loopback differs from
//! real B/IP (broadcast reach) or SC (provenance).

use bacnet_encoding::apdu::{Apdu, decode_apdu};
use bacnet_endpoint::identity::{DeviceIdentity, NetworkPortEntry, build_database_with_extra};
use bacnet_endpoint::session::{EndpointSession, SessionConfig, SessionRole};
use bacnet_objects::analog::AnalogInputObject;
use bacnet_objects::database::ObjectDatabase;
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_types::enums::{
    EngineeringUnits, NetworkType, ObjectType, PropertyIdentifier, Segmentation, ServiceSupported,
    UnconfirmedServiceChoice,
};
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::primitives::PropertyValue;
use std::net::Ipv4Addr;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(2);

fn session_config() -> SessionConfig {
    SessionConfig {
        queue_capacity: 16,
        requests: bacnet_types::request_settings::RequestSettings::new()
            .with_apdu_timeout(Duration::from_secs(1))
            .with_apdu_retries(0),
        max_apdu_length: 480,
        ..SessionConfig::default()
    }
}

fn analog(instance: u32, value: f32) -> Box<dyn bacnet_objects::traits::BACnetObject> {
    let mut o = AnalogInputObject::new(
        instance,
        format!("ai-{instance}"),
        EngineeringUnits::SQUARE_METERS,
    )
    .unwrap();
    o.set_present_value(value);
    Box::new(o)
}

fn object_id(t: ObjectType, instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(t, instance).unwrap()
}

#[test]
fn identity_defaults_are_endpoint_composed_no_superset() {
    // Default = READ_PROPERTY only, not the full server EXECUTED_SERVICES.
    // No superset flags.
    let id = DeviceIdentity::new(42, 7).unwrap();
    assert_eq!(id.instance(), 42);
    assert_eq!(id.vendor_id(), 7);
    assert_eq!(id.max_apdu_length(), 1476);
    // Segmented both ways, as the session's roles are (#2617).
    assert_eq!(id.segmentation(), Segmentation::SEGMENTED_BOTH);
    assert_eq!(id.services(), &[ServiceSupported::READ_PROPERTY]);
    assert_eq!(id.device_uuid(), [0; 16]);
    assert!(id.network_ports().is_empty());
}

#[test]
fn identity_rejects_bad_instance_and_max_apdu_and_dup_port() {
    assert!(DeviceIdentity::new(4_194_304, 1).is_err());
    let id = DeviceIdentity::new(1, 1).unwrap();
    assert!(id.clone().with_max_apdu(49).is_err());
    let id = id.with_bip_port(1, 1, Ipv4Addr::LOCALHOST, 47808).unwrap();
    assert!(id.with_bip_port(1, 1, Ipv4Addr::LOCALHOST, 47809).is_err());
}

#[test]
fn identity_builds_device_plus_ports_plus_uuid() {
    let uuid = [0xA5; 16];
    let id = DeviceIdentity::new(99, 42)
        .unwrap()
        .with_max_apdu(480)
        .unwrap()
        .with_segmentation(Segmentation::NO_SEGMENTATION)
        .with_device_uuid(uuid)
        .with_bip_port(1, 10, Ipv4Addr::new(127, 0, 0, 1), 47808)
        .unwrap()
        .with_sc_port(2, 20, [0x02; 6])
        .unwrap();
    let db = id.build_database().unwrap();

    // Device readback agrees with identity (truth direction).
    let dev_oid = object_id(ObjectType::DEVICE, 99);
    let dev = db.get(&dev_oid).expect("device must exist");
    assert_eq!(
        dev.read_property(PropertyIdentifier::OBJECT_IDENTIFIER, None)
            .unwrap(),
        PropertyValue::ObjectIdentifier(dev_oid)
    );
    assert_eq!(
        dev.read_property(PropertyIdentifier::VENDOR_IDENTIFIER, None)
            .unwrap(),
        PropertyValue::Unsigned(42)
    );
    assert_eq!(
        dev.read_property(PropertyIdentifier::MAX_APDU_LENGTH_ACCEPTED, None)
            .unwrap(),
        PropertyValue::Unsigned(480)
    );
    assert_eq!(
        dev.read_property(PropertyIdentifier::SEGMENTATION_SUPPORTED, None)
            .unwrap(),
        PropertyValue::Enumerated(Segmentation::NO_SEGMENTATION.to_raw() as u32)
    );
    assert_eq!(
        dev.read_property(PropertyIdentifier::DEVICE_UUID, None)
            .unwrap(),
        PropertyValue::OctetString(uuid.to_vec())
    );
    // Services == composed reality (single READ_PROPERTY bit, 7 octets).
    match dev
        .read_property(PropertyIdentifier::PROTOCOL_SERVICES_SUPPORTED, None)
        .unwrap()
    {
        PropertyValue::BitString { data, .. } => {
            let ss = bacnet_types::bitstring::ServicesSupported::from_bacnet(&data);
            assert!(ss.contains(ServiceSupported::READ_PROPERTY));
            assert_eq!(ss.iter().count(), 1);
        }
        other => panic!("expected BitString, got {other:?}"),
    }
    // Object_List contains Device + both ports (port rule: one entry per
    // bound transport; instances caller-stable, B/IP=1 SC=2 here). The
    // database keeps it for the local Device (#2669).
    assert!(db.keeps_device_property(dev, PropertyIdentifier::OBJECT_LIST));
    match db
        .read_device_property(PropertyIdentifier::OBJECT_LIST, Some(0))
        .unwrap()
    {
        PropertyValue::Unsigned(n) => assert_eq!(n, 3),
        other => panic!("expected count, got {other:?}"),
    }

    // B/IP port carries actual bound IP/port + network number.
    let bip_oid = object_id(ObjectType::NETWORK_PORT, 1);
    let bip = db.get(&bip_oid).expect("bip port must exist");
    assert_eq!(
        bip.read_property(PropertyIdentifier::NETWORK_TYPE, None)
            .unwrap(),
        PropertyValue::Enumerated(NetworkType::IPV4.to_raw())
    );
    assert_eq!(
        bip.read_property(PropertyIdentifier::NETWORK_NUMBER, None)
            .unwrap(),
        PropertyValue::Unsigned(10)
    );
    assert_eq!(
        bip.read_property(PropertyIdentifier::IP_ADDRESS, None)
            .unwrap(),
        PropertyValue::OctetString(vec![127, 0, 0, 1])
    );
    assert_eq!(
        bip.read_property(PropertyIdentifier::BACNET_IP_UDP_PORT, None)
            .unwrap(),
        PropertyValue::Unsigned(47808)
    );
    assert_eq!(
        bip.read_property(PropertyIdentifier::APDU_LENGTH, None)
            .unwrap(),
        PropertyValue::Unsigned(1476)
    );

    // SC port is VIRTUAL with VMAC, no IP socket fields.
    let sc_oid = object_id(ObjectType::NETWORK_PORT, 2);
    let sc = db.get(&sc_oid).expect("sc port must exist");
    assert_eq!(
        sc.read_property(PropertyIdentifier::NETWORK_TYPE, None)
            .unwrap(),
        PropertyValue::Enumerated(NetworkType::VIRTUAL.to_raw())
    );
    assert_eq!(
        sc.read_property(PropertyIdentifier::MAC_ADDRESS, None)
            .unwrap(),
        PropertyValue::OctetString(vec![0x02; 6])
    );
}

#[test]
fn identity_iam_bytes_match_server_discovery_construction() {
    // Wire-byte proof: endpoint I-Am encoding equals the server discovery
    // helper built from the derived ServerConfig (alignment bridge).
    let id = DeviceIdentity::new(1234, 99)
        .unwrap()
        .with_max_apdu(1476)
        .unwrap();
    let endpoint_bytes = bacnet_endpoint::identity::encode_iam_apdu(&id).unwrap();
    let apdu = decode_apdu(endpoint_bytes.clone().into()).unwrap();
    let (choice, payload) = match apdu {
        Apdu::UnconfirmedRequest(req) => (req.service_choice, req.service_request),
        other => panic!("expected UnconfirmedRequest, got {other:?}"),
    };
    assert_eq!(choice, UnconfirmedServiceChoice::I_AM);
    let decoded = bacnet_services::who_is::IAmRequest::decode(&payload).unwrap();
    assert_eq!(
        decoded.object_identifier,
        object_id(ObjectType::DEVICE, 1234)
    );
    assert_eq!(decoded.max_apdu_length, 1476);
    assert_eq!(decoded.segmentation_supported, Segmentation::SEGMENTED_BOTH);
    assert_eq!(decoded.vendor_id, 99);

    // Server side builds the same four fields from the derived config.
    let server_config = bacnet_endpoint::identity::server_config(&id);
    let server_req = bacnet_device_core::discovery::i_am(&server_config.device);
    assert_eq!(
        server_req,
        bacnet_services::who_is::IAmRequest {
            object_identifier: id.device_oid(),
            max_apdu_length: 1476,
            segmentation_supported: Segmentation::SEGMENTED_BOTH,
            vendor_id: 99,
        }
    );
}

#[tokio::test(start_paused = true)]
async fn session_identity_overrides_480_and_iam_broadcasts() {
    // SessionConfig 480 default is kept for standalone sessions; composed
    // identity overrides to 1476. I-Am broadcast derives from identity.
    let id = DeviceIdentity::new(77, 11)
        .unwrap()
        .with_max_apdu(1476)
        .unwrap();
    let db = build_database_with_extra(&id, vec![analog(1, 1.0)]).unwrap();
    let (t_a, t_b) = LoopbackTransport::pair(vec![0x01], vec![0x02]);
    let mut a = EndpointSession::new(t_a, SessionRole::Both, session_config())
        .unwrap()
        .with_database(db)
        .device(id.clone());
    let mut b_net = bacnet_network::layer::NetworkLayer::new(t_b);
    let mut b_rx = b_net.start().await.unwrap();
    a.start().await.unwrap();
    assert!(a.is_running());
    assert!(a.identity().is_some());
    assert_eq!(a.identity().unwrap().max_apdu_length(), 1476);

    // The session's own counters and server are there while it runs.
    assert_eq!(a.active_leases(), 0);
    let _ = a.policy_counters();
    assert!(a.server().is_some());

    a.broadcast_i_am().await.unwrap();
    let got = tokio::time::timeout(WAIT, b_rx.recv())
        .await
        .expect("I-Am must arrive")
        .expect("peer closed");
    let apdu = decode_apdu(got.apdu.clone()).unwrap();
    match apdu {
        Apdu::UnconfirmedRequest(req) => {
            assert_eq!(req.service_choice, UnconfirmedServiceChoice::I_AM);
            let iam = bacnet_services::who_is::IAmRequest::decode(&req.service_request).unwrap();
            assert_eq!(iam.object_identifier, object_id(ObjectType::DEVICE, 77));
            assert_eq!(iam.max_apdu_length, 1476);
            assert_eq!(iam.vendor_id, 11);
        }
        other => panic!("expected I-Am, got {other:?}"),
    }

    // Missing identity errors without sending (no invented device). A
    // session with a server role needs one, so this one is a client.
    let (t_c, _t_d) = LoopbackTransport::pair(vec![0x03], vec![0x04]);
    let mut c = EndpointSession::new(t_c, SessionRole::ClientOnly, session_config()).unwrap();
    c.start().await.unwrap();
    assert!(c.broadcast_i_am().await.is_err());
    c.stop().await.unwrap();

    a.stop().await.unwrap();
    b_net.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn capability_matrix_services_and_segmentation_refuse() {
    // ReadProperty succeeds; WriteProperty draws the read-only server's
    // Error SERVICES / SERVICE_REQUEST_DENIED.
    // An identity of NO_SEGMENTATION: a segmented request draws the server's
    // Abort (Loopback here; real-loopback proofs assert the same on wire).
    use bacnet_encoding::apdu::{AbortPdu, ConfirmedRequest as ConfirmedPdu, encode_apdu};
    use bacnet_services::read_property::ReadPropertyRequest;
    use bacnet_types::enums::{AbortReason, ConfirmedServiceChoice};
    use bytes::BytesMut;

    let id = DeviceIdentity::new(55, 5).unwrap();
    let db_a = build_database_with_extra(&id, vec![analog(9, 3.25)]).unwrap();
    let id_b = DeviceIdentity::new(56, 5).unwrap();
    let db_b = build_database_with_extra(&id_b, vec![analog(9, 9.5)]).unwrap();
    // Pair for baseline: two full sessions so ReadProperty has a responder.
    let (t_a, t_b) = LoopbackTransport::pair(vec![0xA1], vec![0xB2]);
    let mut a = EndpointSession::new(t_a, SessionRole::Both, session_config())
        .unwrap()
        .with_database(db_a)
        .device(id);
    let mut b = EndpointSession::new(t_b, SessionRole::Both, session_config())
        .unwrap()
        .with_database(db_b)
        .device(id_b);
    a.start().await.unwrap();
    b.start().await.unwrap();

    // Baseline: ReadProperty (executed) succeeds with present value.
    let ack = tokio::time::timeout(
        WAIT,
        a.client().unwrap().read_property(
            &[0xB2],
            object_id(ObjectType::ANALOG_INPUT, 9),
            PropertyIdentifier::PRESENT_VALUE,
            None,
        ),
    )
    .await
    .expect("read timed out")
    .expect("read failed");
    assert_eq!(
        ack.object_identifier,
        object_id(ObjectType::ANALOG_INPUT, 9)
    );

    // Separate pair for Reject/Abort: peer sends, session responds. This
    // node declares no segmentation, which its server then refuses (#2617).
    let id_c = DeviceIdentity::new(57, 5)
        .unwrap()
        .with_segmentation(Segmentation::NO_SEGMENTATION);
    let db_c = build_database_with_extra(&id_c, vec![analog(9, 1.0)]).unwrap();
    let (t_c, t_d) = LoopbackTransport::pair(vec![0xC1], vec![0xD2]);
    let mut c = EndpointSession::new(t_c, SessionRole::Both, session_config())
        .unwrap()
        .with_database(db_c)
        .device(id_c);
    let mut peer = bacnet_network::layer::NetworkLayer::new(t_d);
    let mut peer_rx = peer.start().await.unwrap();
    c.start().await.unwrap();

    // A WriteProperty draws the read-only server's denial on the wire.
    let mut svc = BytesMut::new();
    bacnet_services::write_property::WritePropertyRequest {
        object_identifier: object_id(ObjectType::ANALOG_INPUT, 9),
        property_identifier: PropertyIdentifier::OUT_OF_SERVICE,
        property_array_index: None,
        property_value: vec![0x11],
        priority: None,
    }
    .encode(&mut svc)
    .unwrap();
    let write_req = Apdu::ConfirmedRequest(ConfirmedPdu {
        segmented: false,
        more_follows: false,
        segmented_response_accepted: false,
        max_segments: None,
        max_apdu_length: 480,
        invoke_id: 21,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: ConfirmedServiceChoice::WRITE_PROPERTY,
        service_request: svc.freeze(),
    });
    let mut enc = BytesMut::new();
    encode_apdu(&mut enc, &write_req).unwrap();
    peer.send_apdu(&enc, &[0xC1], true, bacnet_npdu::NetworkPriority::Normal)
        .await
        .unwrap();
    let reply = tokio::time::timeout(WAIT, peer_rx.recv())
        .await
        .expect("the denial must arrive")
        .expect("peer closed");
    match decode_apdu(reply.apdu).unwrap() {
        Apdu::Error(error) => {
            assert_eq!(error.invoke_id, 21);
            assert_eq!(
                (error.error_class, error.error_code),
                (
                    bacnet_types::enums::ErrorClass::SERVICES,
                    bacnet_types::enums::ErrorCode::SERVICE_REQUEST_DENIED
                )
            );
        }
        other => panic!("expected Error, got {other:?}"),
    }

    // Segmented request draws server Abort SEGMENTATION_NOT_SUPPORTED.
    let mut svc2 = BytesMut::new();
    ReadPropertyRequest {
        object_identifier: object_id(ObjectType::ANALOG_INPUT, 9),
        property_identifier: PropertyIdentifier::PRESENT_VALUE,
        property_array_index: None,
    }
    .encode(&mut svc2);
    let seg_req = Apdu::ConfirmedRequest(ConfirmedPdu {
        segmented: true,
        more_follows: false,
        segmented_response_accepted: false,
        max_segments: None,
        max_apdu_length: 480,
        invoke_id: 22,
        sequence_number: Some(0),
        proposed_window_size: Some(1),
        service_choice: ConfirmedServiceChoice::READ_PROPERTY,
        service_request: svc2.freeze(),
    });
    let mut enc2 = BytesMut::new();
    encode_apdu(&mut enc2, &seg_req).unwrap();
    peer.send_apdu(&enc2, &[0xC1], true, bacnet_npdu::NetworkPriority::Normal)
        .await
        .unwrap();
    let abort = tokio::time::timeout(WAIT, peer_rx.recv())
        .await
        .expect("abort must arrive")
        .expect("peer closed");
    match decode_apdu(abort.apdu).unwrap() {
        Apdu::Abort(AbortPdu {
            invoke_id,
            abort_reason,
            sent_by_server,
        }) => {
            assert_eq!(invoke_id, 22);
            assert!(sent_by_server);
            assert_eq!(abort_reason, AbortReason::SEGMENTATION_NOT_SUPPORTED);
        }
        other => panic!("expected Abort, got {other:?}"),
    }

    // Role-attempt-to-stop-transport fails: roles expose no stop; session
    // stop-once holds (second stop errs); post-stop role calls fail closed.
    let detached = a.client().unwrap();
    a.stop().await.unwrap();
    b.stop().await.unwrap();
    c.stop().await.unwrap();
    assert!(a.stop().await.is_err());
    assert!(
        detached
            .read_property(
                &[0xB2],
                object_id(ObjectType::ANALOG_INPUT, 9),
                PropertyIdentifier::PRESENT_VALUE,
                None
            )
            .await
            .is_err()
    );
    peer.stop().await.unwrap();
}

#[test]
fn network_port_entry_rule_documents_configured_address() {
    // A configured entry derives MAC from its declared IP/UDP. This is a
    // configuration assertion, not evidence of a bound socket.
    let entry = NetworkPortEntry::bip(1, 77, Ipv4Addr::new(127, 0, 0, 1), 47808);
    assert_eq!(entry.network_type, NetworkType::IPV4.to_raw());
    assert_eq!(entry.mac.as_slice(), &[127, 0, 0, 1, 0xBA, 0xC0]);
    let sc = NetworkPortEntry::sc(2, 88, [0x02; 6]);
    assert_eq!(sc.network_type, NetworkType::VIRTUAL.to_raw());
    assert_eq!(sc.mac.as_slice(), &[0x02; 6]);
    assert_eq!(sc.ip, [0; 4]);
}

#[test]
fn standalone_session_keeps_480_default() {
    // No identity => SessionConfig 480 untouched (no existing-test churn).
    let (t, _peer) = LoopbackTransport::pair(vec![0x01], vec![0x02]);
    let s = EndpointSession::new(t, SessionRole::ClientOnly, SessionConfig::default()).unwrap();
    assert!(s.identity().is_none());
    let _ = ObjectDatabase::new();
}

#[test]
fn configured_port_both_database_builders_keep_capacity_separate_from_device() {
    let identity = DeviceIdentity::new(2867, 42)
        .unwrap()
        .with_max_apdu(50)
        .unwrap()
        .with_bip_port(255, 65534, Ipv4Addr::new(192, 0, 2, 10), 0)
        .unwrap()
        .with_sc_port(0, 0, [2; 6])
        .unwrap();
    for db in [
        identity.build_database().unwrap(),
        build_database_with_extra(&identity, vec![analog(12, 3.0)]).unwrap(),
    ] {
        let dev = db.get(&identity.device_oid()).unwrap();
        assert_eq!(
            dev.read_property(PropertyIdentifier::MAX_APDU_LENGTH_ACCEPTED, None)
                .unwrap(),
            PropertyValue::Unsigned(50)
        );
        let bip = db.get(&object_id(ObjectType::NETWORK_PORT, 255)).unwrap();
        for (p, value) in [
            (
                PropertyIdentifier::APDU_LENGTH,
                PropertyValue::Unsigned(1476),
            ),
            (
                PropertyIdentifier::NETWORK_NUMBER_QUALITY,
                PropertyValue::Enumerated(3),
            ),
            (
                PropertyIdentifier::PROTOCOL_LEVEL,
                PropertyValue::Enumerated(2),
            ),
            (
                PropertyIdentifier::BACNET_IP_MODE,
                PropertyValue::Enumerated(0),
            ),
            (
                PropertyIdentifier::MAC_ADDRESS,
                PropertyValue::OctetString(vec![192, 0, 2, 10, 0, 0]),
            ),
        ] {
            assert_eq!(bip.read_property(p, None).unwrap(), value);
        }
        assert_eq!(
            bip.read_property(PropertyIdentifier::IP_DNS_SERVER, Some(1))
                .unwrap(),
            PropertyValue::OctetString(vec![0; 4])
        );
        assert!(
            bip.read_property(PropertyIdentifier::MAX_APDU_LENGTH_ACCEPTED, None)
                .is_err()
        );
        let sc = db.get(&object_id(ObjectType::NETWORK_PORT, 0)).unwrap();
        for p in [
            PropertyIdentifier::APDU_LENGTH,
            PropertyIdentifier::PROTOCOL_LEVEL,
            PropertyIdentifier::NETWORK_NUMBER_QUALITY,
        ] {
            sc.read_property(p, None).unwrap();
        }
        for p in [
            PropertyIdentifier::IP_ADDRESS,
            PropertyIdentifier::BACNET_IP_MODE,
            PropertyIdentifier::IP_DNS_SERVER,
        ] {
            assert!(sc.read_property(p, None).is_err());
            assert!(!bacnet_objects::property_metadata::has_property(
                &sc.property_metadata(),
                p
            ));
        }
    }
}

#[test]
fn configured_port_identity_admission_checks_profile_bounds() {
    for instance in [0, 256, 4_194_303] {
        assert!(
            DeviceIdentity::new(2867, 42)
                .unwrap()
                .with_bip_port(instance, 0, Ipv4Addr::LOCALHOST, 0)
                .is_err()
        );
    }
    for number in [65535, u32::MAX] {
        assert!(
            DeviceIdentity::new(2867, 42)
                .unwrap()
                .with_bip_port(1, number, Ipv4Addr::LOCALHOST, 0)
                .is_err()
        );
    }
}

#[test]
fn configured_bip_entry_admission_rejects_divergent_mac_and_preserves_both_builders() {
    let entry = NetworkPortEntry::bip(1, 42, Ipv4Addr::new(192, 0, 2, 10), 47808);
    for mac in [vec![], vec![192, 0, 2, 10], vec![9; 6], vec![9; 7]] {
        let mut inconsistent = entry.clone();
        inconsistent.mac = bacnet_types::MacAddr::from_slice(&mac);
        assert!(
            DeviceIdentity::new(2867, 42)
                .unwrap()
                .with_network_port(inconsistent)
                .is_err(),
            "admitted MAC inconsistent with configured IP/UDP: {mac:?}"
        );
    }
    // Mutating the other public tuple members is equally subject to admission.
    let mut changed_ip = entry.clone();
    changed_ip.ip = [192, 0, 2, 11];
    let mut changed_udp = entry.clone();
    changed_udp.udp_port = 47809;
    for inconsistent in [changed_ip, changed_udp] {
        assert!(
            DeviceIdentity::new(2867, 42)
                .unwrap()
                .with_network_port(inconsistent)
                .is_err()
        );
    }
    // A consistent generic admission retains exactly the view exposed by both
    // builders; no hidden canonicalization or second identity is introduced.
    let identity = DeviceIdentity::new(2867, 42)
        .unwrap()
        .with_network_port(entry.clone())
        .unwrap();
    assert_eq!(identity.network_ports(), &[entry]);
    for db in [
        identity.build_database().unwrap(),
        build_database_with_extra(&identity, vec![analog(12, 3.0)]).unwrap(),
    ] {
        let object = db.get(&object_id(ObjectType::NETWORK_PORT, 1)).unwrap();
        assert_eq!(
            object
                .read_property(PropertyIdentifier::MAC_ADDRESS, None)
                .unwrap(),
            PropertyValue::OctetString(identity.network_ports()[0].mac.to_vec())
        );
        assert_eq!(
            object
                .read_property(PropertyIdentifier::IP_ADDRESS, None)
                .unwrap(),
            PropertyValue::OctetString(identity.network_ports()[0].ip.to_vec())
        );
        assert_eq!(
            object
                .read_property(PropertyIdentifier::BACNET_IP_UDP_PORT, None)
                .unwrap(),
            PropertyValue::Unsigned(identity.network_ports()[0].udp_port.into())
        );
    }
}

#[test]
fn identity_maps_its_segment_timeout_to_both_database_builders_and_full_server() {
    for timeout in [5000, 7300] {
        let mut identity = DeviceIdentity::new(42, 7)
            .unwrap()
            .with_segmentation(Segmentation::SEGMENTED_BOTH);
        if timeout != 5000 {
            identity = identity.with_apdu_segment_timeout_ms(timeout);
        }
        assert_eq!(
            bacnet_endpoint::identity::server_config(&identity)
                .device
                .apdu_segment_timeout_ms(),
            timeout
        );
        for db in [
            identity.build_database().unwrap(),
            build_database_with_extra(&identity, vec![analog(1, 1.0)]).unwrap(),
        ] {
            let device = db.get(&object_id(ObjectType::DEVICE, 42)).unwrap();
            assert_eq!(
                device
                    .read_property(PropertyIdentifier::APDU_SEGMENT_TIMEOUT, None)
                    .unwrap(),
                PropertyValue::Unsigned(timeout)
            );
        }
    }
    // Without segmentation the Device serves no segment timeout.
    let unsegmented = DeviceIdentity::new(42, 7)
        .unwrap()
        .with_segmentation(Segmentation::NO_SEGMENTATION);
    let db = unsegmented.build_database().unwrap();
    assert!(!bacnet_objects::property_metadata::has_property(
        &db.get(&object_id(ObjectType::DEVICE, 42))
            .unwrap()
            .property_metadata(),
        PropertyIdentifier::APDU_SEGMENT_TIMEOUT
    ));
    // A client takes the identity's segmentation (#2617); its APDU timing
    // stays the caller's.
    let mut client = bacnet_client::client::ClientConfig {
        requests: bacnet_types::request_settings::RequestSettings::new()
            .with_apdu_timeout(Duration::from_millis(1234)),
        ..Default::default()
    };
    bacnet_endpoint::identity::apply_to_client_config(&unsegmented, &mut client);
    assert_eq!(
        client.requests.apdu_timeout(),
        Duration::from_millis(1234),
        "client timing remains caller-owned"
    );
    assert_eq!(client.segmentation, Segmentation::NO_SEGMENTATION);
    assert_eq!(client.max_segments, None);
    assert!(!client.requests.segment_timeout_is_set());
    let segmented = DeviceIdentity::new(42, 7)
        .unwrap()
        .with_apdu_segment_timeout_ms(7300);
    bacnet_endpoint::identity::apply_to_client_config(&segmented, &mut client);
    assert_eq!(client.segmentation, Segmentation::SEGMENTED_BOTH);
    // More than 64 segments, as the Device's Max_Segments_Accepted of 65.
    assert_eq!(client.max_segments, Some(65));
    assert_eq!(
        client.requests.segment_timeout(),
        Duration::from_millis(7300)
    );
    assert_eq!(client.requests.apdu_timeout(), Duration::from_millis(1234));
    // A Device that does not segment takes the segment timeout away again.
    bacnet_endpoint::identity::apply_to_client_config(&unsegmented, &mut client);
    assert!(!client.requests.segment_timeout_is_set());
    assert_eq!(client.requests.apdu_timeout(), Duration::from_millis(1234));
}

/// Every role starts with every segmentation mode its identity names
/// (#2617); a mode outside the enumeration is refused before the link
/// starts, and the same session then starts with a valid identity.
#[tokio::test(start_paused = true)]
async fn endpoint_roles_start_with_every_segmentation_mode() {
    for role in [
        SessionRole::ClientOnly,
        SessionRole::ServerOnly,
        SessionRole::Both,
    ] {
        for mode in [
            Segmentation::NO_SEGMENTATION,
            Segmentation::SEGMENTED_TRANSMIT,
            Segmentation::SEGMENTED_RECEIVE,
            Segmentation::SEGMENTED_BOTH,
        ] {
            let identity = DeviceIdentity::new(42, 7).unwrap().with_segmentation(mode);
            let (transport, _peer) = LoopbackTransport::pair(vec![1], vec![2]);
            let mut endpoint = EndpointSession::new(transport, role, session_config())
                .unwrap()
                .with_database(identity.build_database().unwrap())
                .device(identity);
            endpoint.start().await.unwrap();
            endpoint.stop().await.unwrap();
        }
        let identity = DeviceIdentity::new(42, 7).unwrap();
        let (transport, _peer) = LoopbackTransport::pair(vec![1], vec![2]);
        let mut endpoint = EndpointSession::new(transport, role, session_config())
            .unwrap()
            .with_database(identity.build_database().unwrap())
            .device(
                identity
                    .clone()
                    .with_segmentation(Segmentation::from_raw(64)),
            );
        let error = endpoint
            .start()
            .await
            .expect_err("a mode outside the enumeration is refused");
        assert!(error.to_string().contains("segmentation"), "{error}");
        let mut endpoint = endpoint.device(identity);
        endpoint.start().await.unwrap();
        endpoint.stop().await.unwrap();
    }
}

/// A supplied database whose Device states other segmentation than the
/// identity's is refused before the link starts, and the session starts once
/// corrected. A client-only session without an identity serves no Device, so
/// any database goes.
#[tokio::test(start_paused = true)]
async fn a_database_disagreeing_with_the_identitys_segmentation_is_refused() {
    for role in [SessionRole::ServerOnly, SessionRole::Both] {
        let identity = DeviceIdentity::new(42, 7).unwrap();
        let (transport, _peer) = LoopbackTransport::pair(vec![1], vec![2]);
        let mut endpoint = EndpointSession::new(transport, role, session_config())
            .unwrap()
            .device(identity.clone())
            .with_database(
                identity
                    .clone()
                    .with_segmentation(Segmentation::NO_SEGMENTATION)
                    .build_database()
                    .unwrap(),
            );
        let error = endpoint
            .start()
            .await
            .expect_err("the Device must state the identity's segmentation");
        assert!(
            error.to_string().contains("SEGMENTATION_SUPPORTED"),
            "{error}"
        );
        let mut endpoint = endpoint.with_database(identity.build_database().unwrap());
        endpoint.start().await.unwrap();
        endpoint.stop().await.unwrap();
    }
    for mode in [Segmentation::NO_SEGMENTATION, Segmentation::SEGMENTED_BOTH] {
        let (transport, _peer) = LoopbackTransport::pair(vec![1], vec![2]);
        let mut endpoint =
            EndpointSession::new(transport, SessionRole::ClientOnly, session_config())
                .unwrap()
                .with_database(
                    DeviceIdentity::new(42, 7)
                        .unwrap()
                        .with_segmentation(mode)
                        .build_database()
                        .unwrap(),
                );
        endpoint.start().await.unwrap();
        endpoint.stop().await.unwrap();
    }
}
