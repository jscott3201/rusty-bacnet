//! The seed inputs in `seeds/ops_decode/`: every file replayed through
//! [`check`](crate::check), and the generated ones built here.
//!
//! Each seed is a selector octet (0 for B/IP, 1 for B/IPv6, 2 for
//! BACnet/SC, 3 for MS/TP, as [`LINKS`](crate::LINKS) orders them) and a
//! frame built with ops-core's decode builders
//! (`bacnet_ops_core::decode::testing`), or an NPDU or an APDU on its own
//! for the bare readers. The APDUs of the services the tree names field by
//! field are built with the stack's own encoders, as ops-core's service
//! tests build theirs, and each goes in three seeds: in a B/IP frame, as an
//! NPDU and as an APDU. The rest cover every link, a routed NPDU, a
//! segment, a NAK on each BVLC link, frames the decode refuses, and two
//! repeats (one an APDU, one a B/IP frame) of a value holding more
//! elements than the tag walk reads.
//! [`generated_seeds_are_saved`] holds the files to what this module
//! builds: `SEEDS_WRITE=1 cargo test` writes them again. A minimized
//! failing input saved under `seeds/ops_decode/` is replayed like any
//! other seed.

use std::fs;
use std::path::{Path, PathBuf};

use bacnet_encoding::apdu::{Apdu, ComplexAck, ConfirmedRequest, UnconfirmedRequest, encode_apdu};
use bacnet_encoding::constructed::{
    encode_event_notification, encode_health, encode_sc_direct_connection,
    encode_sc_failed_connection_request, encode_sc_hub_connection,
    encode_sc_hub_function_connection,
};
use bacnet_encoding::tags::tree::MAX_TAG_TREE_NODES;
use bacnet_mstp_codec::FrameType;
use bacnet_ops_core::decode::testing;
use bacnet_ops_core::decode::tree::{Field, decode_apdu_tree, decode_tree};
use bacnet_services::alarm_event::{
    EventNotificationRequest, EventSummary, GetEventInformationAck, GetEventInformationRequest,
    NotificationParameters,
};
use bacnet_services::cov::CovNotificationRequest;
use bacnet_services::device_mgmt::{DeviceCommunicationControlRequest, ReinitializeDeviceRequest};
use bacnet_services::read_property::ReadPropertyRequest;
use bacnet_services::rpm::{
    ReadAccessResult, ReadPropertyMultipleACK, ReadPropertyMultipleRequest, ReadResultElement,
};
use bacnet_services::write_property::WritePropertyRequest;
use bacnet_types::bitstring::EventTransitionBits;
use bacnet_types::constructed::{
    BACnetHealth, BACnetHostAddress, BACnetHostNPort, BACnetPropertyValue,
    BACnetSCDirectConnection, BACnetSCFailedConnectionRequest, BACnetSCHubConnection,
    BACnetSCHubFunctionConnection, PropertyReference, ReadAccessSpecification,
};
use bacnet_types::enums::{
    ConfirmedServiceChoice as Confirmed, EnableDisable, ErrorClass, ErrorCode, EventState,
    EventType, NotifyType, ObjectType, PropertyIdentifier as P, ReinitializedState,
    ScConnectionState, UnconfirmedServiceChoice as Unconfirmed,
};
use bacnet_types::primitives::{BACnetTimeStamp, ObjectIdentifier, StatusFlags};
use bytes::{Bytes, BytesMut};

const BIP: u8 = 0;
const BIP6: u8 = 1;
const SC: u8 = 2;
const MSTP: u8 = 3;

/// A Real of 72.5, application-tagged.
const REAL_72_5: [u8; 5] = [0x44, 0x42, 0x91, 0x00, 0x00];
/// Status flags with none set.
const NO_FLAGS: [u8; 3] = [0x82, 0x04, 0x00];

fn directory() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds/ops_decode")
}

/// `octets` after the selector octet `link`.
fn input(link: u8, octets: &[u8]) -> Vec<u8> {
    let mut input = vec![link];
    input.extend_from_slice(octets);
    input
}

/// A repeat ([`expand`](crate::expand)) on link `link` that stands for
/// `octets`, whose last two octets follow a run of `count` Nulls: the run
/// is one Null repeated. The selector takes the repeat, and the bounds on
/// it leave the whole run.
fn null_repeat(link: u8, octets: &[u8], count: usize) -> Vec<u8> {
    let end = octets.len() - 2;
    let start = end - count;
    assert!(octets[start..end].iter().all(|&octet| octet == 0x00));
    let prefix = &octets[..start];
    let mut input = vec![link | crate::REPEAT];
    input.extend_from_slice(&u16::try_from(count).expect("a count").to_be_bytes());
    input.push(u8::try_from(prefix.len()).expect("a short prefix"));
    input.extend_from_slice(prefix);
    input.extend_from_slice(&[1, 0x00]);
    input.extend_from_slice(&octets[end..]);
    let (_, _, expanded) = crate::split(&input).expect("a selector");
    assert_eq!(
        expanded.as_ref(),
        octets,
        "the repeat stands for every octet"
    );
    input
}

fn oid(object_type: ObjectType, instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(object_type, instance).expect("an instance in range")
}

fn encoded(apdu: &Apdu) -> Vec<u8> {
    let mut out = BytesMut::new();
    encode_apdu(&mut out, apdu).expect("an APDU the encoder takes");
    out.to_vec()
}

fn request(service: Confirmed, params: BytesMut) -> Apdu {
    Apdu::ConfirmedRequest(ConfirmedRequest {
        segmented: false,
        more_follows: false,
        segmented_response_accepted: true,
        max_segments: None,
        max_apdu_length: 1476,
        invoke_id: 1,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: service,
        service_request: params.freeze(),
    })
}

fn unconfirmed(service: Unconfirmed, params: BytesMut) -> Apdu {
    Apdu::UnconfirmedRequest(UnconfirmedRequest {
        service_choice: service,
        service_request: params.freeze(),
    })
}

fn ack(service: Confirmed, params: BytesMut) -> Apdu {
    Apdu::ComplexAck(ComplexAck {
        segmented: false,
        more_follows: false,
        invoke_id: 1,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: service,
        service_ack: params.freeze(),
    })
}

fn rpm_request() -> Apdu {
    let mut params = BytesMut::new();
    ReadPropertyMultipleRequest {
        list_of_read_access_specs: vec![ReadAccessSpecification {
            object_identifier: oid(ObjectType::ANALOG_INPUT, 1),
            list_of_property_references: vec![
                PropertyReference {
                    property_identifier: P::PRESENT_VALUE,
                    property_array_index: None,
                },
                PropertyReference {
                    property_identifier: P::PRIORITY_ARRAY,
                    property_array_index: Some(3),
                },
            ],
        }],
    }
    .encode(&mut params)
    .expect("a request the encoder takes");
    request(Confirmed::READ_PROPERTY_MULTIPLE, params)
}

fn rpm_ack() -> Apdu {
    let element = |property, value: Option<&[u8]>, error| ReadResultElement {
        property_identifier: property,
        property_array_index: None,
        property_value: value.map(Bytes::copy_from_slice),
        error,
    };
    let mut params = BytesMut::new();
    ReadPropertyMultipleACK {
        list_of_read_access_results: vec![ReadAccessResult {
            object_identifier: oid(ObjectType::ANALOG_INPUT, 1),
            list_of_results: vec![
                element(P::PRESENT_VALUE, Some(&REAL_72_5), None),
                element(P::STATUS_FLAGS, Some(&NO_FLAGS), None),
                element(
                    P::DESCRIPTION,
                    None,
                    Some((ErrorClass::PROPERTY, ErrorCode::UNKNOWN_PROPERTY)),
                ),
            ],
        }],
    }
    .encode(&mut params)
    .expect("an ACK the encoder takes");
    ack(Confirmed::READ_PROPERTY_MULTIPLE, params)
}

/// A BACnet/SC Network Port's status rows and health (#2852), each written
/// by the encoder the port serves with: a hub connection, a hub function's
/// connection, a dialled and an accepted direct connection (the URI and
/// the details holding a terminal escape), a refused request, and health.
fn sc_port_ack() -> Apdu {
    fn octets<T>(
        values: &[T],
        encode: fn(&mut BytesMut, &T) -> Result<(), bacnet_types::error::Error>,
    ) -> Vec<u8> {
        let mut out = BytesMut::new();
        for value in values {
            encode(&mut out, value).expect("a record the encoder takes");
        }
        out.to_vec()
    }
    let peer = BACnetHostNPort {
        host: BACnetHostAddress::Ip([192, 0, 2, 7].into()),
        port: 47808,
    };
    let hub = BACnetSCHubConnection {
        connection_state: ScConnectionState::DISCONNECTED_WITH_ERRORS,
        error: Some((ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT)),
        error_details: Some("no ack".into()),
        ..BACnetSCHubConnection::NEVER
    };
    let accepted = BACnetSCHubFunctionConnection {
        connection_state: ScConnectionState::CONNECTED,
        connect_timestamp: BACnetSCHubConnection::NEVER.connect_timestamp,
        disconnect_timestamp: BACnetSCHubConnection::NEVER.disconnect_timestamp,
        peer_address: peer.clone(),
        peer_vmac: [2, 0, 0, 0, 0, 0x1a],
        peer_uuid: [0x11; 16],
        error: None,
        error_details: None,
    };
    let dialled = BACnetSCDirectConnection {
        uri: "wss://peer\u{1b}[2J.example".into(),
        connection_state: ScConnectionState::FAILED_TO_CONNECT,
        connect_timestamp: BACnetSCHubConnection::NEVER.connect_timestamp,
        disconnect_timestamp: BACnetSCHubConnection::NEVER.disconnect_timestamp,
        peer_address: None,
        peer_vmac: None,
        peer_uuid: None,
        error: Some((ErrorClass::COMMUNICATION, ErrorCode::TLS_ERROR)),
        error_details: Some("bad\ncert".into()),
    };
    let answered = BACnetSCDirectConnection {
        uri: String::new(),
        connection_state: ScConnectionState::CONNECTED,
        peer_address: Some(peer.clone()),
        peer_vmac: Some([2, 0, 0, 0, 0, 0x1b]),
        peer_uuid: Some([0x22; 16]),
        error: None,
        error_details: None,
        ..dialled.clone()
    };
    let refused = BACnetSCFailedConnectionRequest {
        timestamp: BACnetSCHubConnection::NEVER.connect_timestamp,
        peer_address: peer,
        peer_vmac: None,
        peer_uuid: None,
        error: (ErrorClass::COMMUNICATION, ErrorCode::NODE_DUPLICATE_VMAC),
        error_details: None,
    };
    let health = BACnetHealth {
        timestamp: BACnetSCHubConnection::NEVER.connect_timestamp,
        result: (ErrorClass::PROPERTY, ErrorCode::VALUE_OUT_OF_RANGE),
        property: Some(P::SC_PRIMARY_HUB_URI),
        details: Some("no such host".into()),
    };
    let values = [
        (
            P::SC_PRIMARY_HUB_CONNECTION_STATUS,
            octets(&[hub], encode_sc_hub_connection),
        ),
        (
            P::SC_HUB_FUNCTION_CONNECTION_STATUS,
            octets(&[accepted], encode_sc_hub_function_connection),
        ),
        (
            P::SC_DIRECT_CONNECT_CONNECTION_STATUS,
            octets(&[dialled, answered], encode_sc_direct_connection),
        ),
        (
            P::SC_FAILED_CONNECTION_REQUESTS,
            octets(&[refused], encode_sc_failed_connection_request),
        ),
        (P::CURRENT_HEALTH, octets(&[health], encode_health)),
    ];
    let mut params = BytesMut::new();
    ReadPropertyMultipleACK {
        list_of_read_access_results: vec![ReadAccessResult {
            object_identifier: oid(ObjectType::NETWORK_PORT, 1),
            list_of_results: values
                .into_iter()
                .map(|(property, value)| ReadResultElement {
                    property_identifier: property,
                    property_array_index: None,
                    property_value: Some(Bytes::from(value)),
                    error: None,
                })
                .collect(),
        }],
    }
    .encode(&mut params)
    .expect("an ACK the encoder takes");
    ack(Confirmed::READ_PROPERTY_MULTIPLE, params)
}

fn write_property() -> Apdu {
    let mut params = BytesMut::new();
    WritePropertyRequest {
        object_identifier: oid(ObjectType::ANALOG_OUTPUT, 1),
        property_identifier: P::PRESENT_VALUE,
        property_array_index: None,
        property_value: REAL_72_5.to_vec(),
        priority: Some(8),
    }
    .encode(&mut params)
    .expect("a request the encoder takes");
    request(Confirmed::WRITE_PROPERTY, params)
}

fn cov_params() -> BytesMut {
    let value = |property, value: &[u8]| BACnetPropertyValue {
        property_identifier: property,
        property_array_index: None,
        value: value.to_vec(),
        priority: None,
    };
    let mut params = BytesMut::new();
    CovNotificationRequest {
        subscriber_process_identifier: 7,
        initiating_device_identifier: oid(ObjectType::DEVICE, 5),
        monitored_object_identifier: oid(ObjectType::BINARY_INPUT, 1),
        time_remaining: 300,
        list_of_values: vec![
            value(P::PRESENT_VALUE, &[0x91, 0x00]),
            value(P::STATUS_FLAGS, &NO_FLAGS),
        ],
    }
    .encode(&mut params)
    .expect("a notification the encoder takes");
    params
}

fn event_params(message: Option<&str>) -> BytesMut {
    let mut params = BytesMut::new();
    encode_event_notification(
        &EventNotificationRequest {
            process_identifier: 1,
            initiating_device_identifier: oid(ObjectType::DEVICE, 5),
            event_object_identifier: oid(ObjectType::ANALOG_INPUT, 2),
            timestamp: BACnetTimeStamp::SequenceNumber(42),
            notification_class: 10,
            priority: 100,
            event_type: EventType::OUT_OF_RANGE,
            message_text: message.map(str::to_string),
            notify_type: NotifyType::ALARM,
            ack_required: true,
            from_state: EventState::NORMAL,
            to_state: EventState::HIGH_LIMIT,
            event_values: Some(NotificationParameters::OutOfRange {
                exceeding_value: 101.5,
                status_flags: StatusFlags::IN_ALARM,
                deadband: 1.0,
                exceeded_limit: 100.0,
            }),
        },
        &mut params,
    )
    .expect("a notification the encoder takes");
    params
}

fn get_event_information() -> Apdu {
    let mut params = BytesMut::new();
    GetEventInformationRequest {
        last_received_object_identifier: Some(oid(ObjectType::ANALOG_INPUT, 3)),
    }
    .encode(&mut params);
    request(Confirmed::GET_EVENT_INFORMATION, params)
}

fn get_event_information_ack() -> Apdu {
    let mut params = BytesMut::new();
    GetEventInformationAck {
        list_of_event_summaries: vec![EventSummary {
            object_identifier: oid(ObjectType::ANALOG_INPUT, 2),
            event_state: EventState::HIGH_LIMIT,
            acknowledged_transitions: EventTransitionBits::TO_FAULT
                | EventTransitionBits::TO_NORMAL,
            event_timestamps: [
                BACnetTimeStamp::SequenceNumber(42),
                BACnetTimeStamp::SequenceNumber(0),
                BACnetTimeStamp::SequenceNumber(7),
            ],
            notify_type: NotifyType::ALARM,
            event_enable: EventTransitionBits::all(),
            event_priorities: [3, 5, 200],
        }],
        more_events: false,
    }
    .encode(&mut params)
    .expect("an ACK the encoder takes");
    ack(Confirmed::GET_EVENT_INFORMATION, params)
}

fn device_communication_control() -> Apdu {
    let mut params = BytesMut::new();
    DeviceCommunicationControlRequest {
        time_duration: Some(60),
        enable_disable: EnableDisable::DISABLE_INITIATION,
        password: Some("Zq7-hunter2".into()),
    }
    .encode(&mut params)
    .expect("a request the encoder takes");
    request(Confirmed::DEVICE_COMMUNICATION_CONTROL, params)
}

fn reinitialize_device() -> Apdu {
    let mut params = BytesMut::new();
    ReinitializeDeviceRequest {
        reinitialized_state: ReinitializedState::WARMSTART,
        password: Some("Zq7-hunter2".into()),
    }
    .encode(&mut params)
    .expect("a request the encoder takes");
    request(Confirmed::REINITIALIZE_DEVICE, params)
}

/// The first segment of a ReadProperty-ACK.
fn segment() -> Apdu {
    let mut params = BytesMut::new();
    ReadPropertyRequest {
        object_identifier: oid(ObjectType::ANALOG_INPUT, 1),
        property_identifier: P::PRESENT_VALUE,
        property_array_index: None,
    }
    .encode(&mut params);
    Apdu::ComplexAck(ComplexAck {
        segmented: true,
        more_follows: true,
        invoke_id: 1,
        sequence_number: Some(0),
        proposed_window_size: Some(4),
        service_choice: Confirmed::READ_PROPERTY,
        service_ack: params.freeze(),
    })
}

/// The APDUs of the services the tree names field by field, and a segment.
fn named() -> Vec<(&'static str, Apdu)> {
    vec![
        ("rp-request", testing::rp_request(1)),
        ("rp-ack", testing::rp_ack(1)),
        ("rpm-request", rpm_request()),
        ("rpm-ack", rpm_ack()),
        ("rpm-ack-sc-port", sc_port_ack()),
        ("write-property", write_property()),
        (
            "cov-confirmed",
            request(Confirmed::CONFIRMED_COV_NOTIFICATION, cov_params()),
        ),
        (
            "cov-unconfirmed",
            unconfirmed(Unconfirmed::UNCONFIRMED_COV_NOTIFICATION, cov_params()),
        ),
        (
            "event-confirmed",
            request(
                Confirmed::CONFIRMED_EVENT_NOTIFICATION,
                event_params(Some("Zone hot")),
            ),
        ),
        (
            "event-unconfirmed",
            unconfirmed(
                Unconfirmed::UNCONFIRMED_EVENT_NOTIFICATION,
                event_params(None),
            ),
        ),
        ("gei-request", get_event_information()),
        ("gei-ack", get_event_information_ack()),
        ("dcc", device_communication_control()),
        ("reinitialize", reinitialize_device()),
        ("segment", segment()),
        ("error", testing::error(1, Confirmed::READ_PROPERTY)),
        ("i-am", testing::i_am(1234)),
    ]
}

/// An MS/TP frame of `npdu` with its last octet, part of its data check,
/// changed.
fn bad_data_check(frame_type: FrameType, npdu: &[u8]) -> Vec<u8> {
    let mut frame = testing::mstp(frame_type, 1, 2, npdu);
    if let Some(last) = frame.last_mut() {
        *last ^= 0xFF;
    }
    frame
}

/// Every generated seed: its file name and octets.
fn generated() -> Vec<(String, Vec<u8>)> {
    let mut seeds = Vec::new();
    for (name, apdu) in named() {
        let npdu = testing::npdu(&apdu, matches!(apdu, Apdu::ConfirmedRequest(_)));
        seeds.push((
            format!("bip-{name}"),
            input(BIP, &testing::bip(&npdu, false)),
        ));
        seeds.push((format!("npdu-{name}"), input(BIP, &npdu)));
        seeds.push((format!("apdu-{name}"), input(BIP, &encoded(&apdu))));
    }

    let request = testing::npdu(&testing::rp_request(7), true);
    let i_am = testing::npdu(&testing::i_am(1234), false);
    let bip_mac = [192, 0, 2, 9, 0xBA, 0xC0];
    let routed = testing::routed_npdu(&testing::i_am(5), false, Some((2, &bip_mac)));
    // Private transfer parameters the tree walks tag by tag: a context
    // tag, a constructed one holding a Real and a character string, and
    // an unclosed opening tag.
    let tags = testing::unconfirmed(&[
        0x09, 0x05, 0x2E, 0x44, 0x42, 0x91, 0x00, 0x00, 0x75, 0x03, 0x00, 0x48, 0x69, 0x2F, 0x3E,
        0x21, 0x01,
    ]);
    // A ReadProperty-ACK of an octet string long enough to need an
    // extended frame.
    let mut long_value = vec![0x65, 0xFE, 0x02, 0x08];
    long_value.extend((0..520u16).map(|n| n.to_le_bytes()[0]));
    let long = testing::npdu(&testing::rp_ack_with(9, long_value), false);
    let mut forwarded = vec![0x81, 0x04, 0x00, 0x00];
    forwarded.extend_from_slice(&bip_mac);
    forwarded.extend_from_slice(&i_am);
    let length = u16::try_from(forwarded.len()).expect("a short frame");
    forwarded[2..4].copy_from_slice(&length.to_be_bytes());
    let unicast = testing::bip(&request, false);
    // A ReadProperty-ACK whose value is a constructed [0] holding more
    // Nulls than the tag walk reads: its decoder reads the value whole,
    // and the walk stops inside the [0].
    let mut nulls = vec![0x0E];
    nulls.extend(std::iter::repeat_n(0x00, MAX_TAG_TREE_NODES));
    nulls.push(0x0F);
    let nulls = testing::rp_ack_with(3, nulls);
    seeds.push((
        "apdu-null-repeat".to_string(),
        null_repeat(BIP, &encoded(&nulls), MAX_TAG_TREE_NODES),
    ));
    seeds.push((
        "bip-null-repeat".to_string(),
        null_repeat(
            BIP,
            &testing::bip(&testing::npdu(&nulls, false), false),
            MAX_TAG_TREE_NODES,
        ),
    ));

    seeds.extend([
        (
            "bip-routed-i-am".to_string(),
            input(BIP, &testing::bip(&routed, true)),
        ),
        ("bip-forwarded".to_string(), input(BIP, &forwarded)),
        (
            "bip-private-transfer-tags".to_string(),
            input(BIP, &testing::bip(&testing::npdu(&tags, false), false)),
        ),
        ("bip-nak".to_string(), input(BIP, &testing::bip_nak())),
        (
            "bip-short-length".to_string(),
            input(BIP, &unicast[..unicast.len() - 2]),
        ),
        (
            "bip6-i-am".to_string(),
            input(BIP6, &testing::bip6_broadcast(&i_am)),
        ),
        (
            "sc-request".to_string(),
            input(SC, &testing::sc_npdu(&request, Some([2, 0, 0, 0, 0, 9]))),
        ),
        (
            "sc-broadcast".to_string(),
            input(SC, &testing::sc_npdu(&i_am, Some([0xFF; 6]))),
        ),
        ("sc-nak".to_string(), input(SC, &testing::sc_nak(0x0009))),
        (
            "mstp-data".to_string(),
            input(
                MSTP,
                &testing::mstp(FrameType::BACNET_DATA_EXPECTING_REPLY, 1, 2, &request),
            ),
        ),
        (
            "mstp-token".to_string(),
            input(MSTP, &testing::mstp(FrameType::TOKEN, 1, 2, &[])),
        ),
        (
            "mstp-extended".to_string(),
            input(
                MSTP,
                &testing::mstp(
                    FrameType::BACNET_EXTENDED_DATA_NOT_EXPECTING_REPLY,
                    0xFF,
                    2,
                    &long,
                ),
            ),
        ),
        (
            "mstp-bad-data-crc".to_string(),
            input(
                MSTP,
                &bad_data_check(FrameType::BACNET_DATA_EXPECTING_REPLY, &request),
            ),
        ),
        (
            "mstp-bad-crc32k".to_string(),
            input(
                MSTP,
                &bad_data_check(FrameType::BACNET_EXTENDED_DATA_NOT_EXPECTING_REPLY, &long),
            ),
        ),
        ("empty".to_string(), vec![BIP]),
    ]);
    seeds
}

#[test]
fn generated_seeds_are_saved() {
    let write = std::env::var_os("SEEDS_WRITE").is_some();
    for (name, octets) in generated() {
        let path = directory().join(&name);
        if write {
            fs::create_dir_all(directory()).unwrap();
            fs::write(&path, &octets).unwrap();
        }
        let saved = fs::read(&path).unwrap_or_else(|error| {
            panic!(
                "{}: {error}; SEEDS_WRITE=1 cargo test writes it",
                path.display()
            )
        });
        assert_eq!(saved, octets, "{} is stale", path.display());
    }
}

/// The frame seeds decode as their link without a parse error, but for
/// those built to be refused, and every named APDU decodes on its own.
#[test]
fn generated_seeds_decode_as_built() {
    use bacnet_ops_core::decode::frame::summarize_frame;

    let refused = ["bip-short-length", "mstp-bad-data-crc", "mstp-bad-crc32k"];
    for (name, octets) in generated() {
        let (framing, _, frame) = crate::split(&octets).unwrap();
        if name.ends_with("-null-repeat") {
            // The walk stops at its bound inside the [0] in the value, which
            // the value's decoder reads whole: the deep stop.
            let tree = if name.starts_with("apdu-") {
                vec![decode_apdu_tree(&frame)]
            } else {
                decode_tree(framing, &frame)
            };
            let path = stop_path(&tree).unwrap_or_else(|| panic!("{name}: the walk doesn't stop"));
            let [.., value, member, _] = path.as_slice() else {
                panic!("{name}: {path:?}");
            };
            assert!(value.starts_with("Value: "), "{name}: {path:?}");
            assert_eq!(*member, "[0] opening", "{name}: {path:?}");
        }
        if name.starts_with("npdu-") || name.starts_with("apdu-") || name == "empty" {
            continue;
        }
        let summary = summarize_frame(framing, &frame);
        assert_eq!(
            summary.parse_error.is_some(),
            refused.contains(&name.as_str()),
            "{name}: {summary:?}"
        );
    }
    for (name, apdu) in named() {
        let tree = decode_apdu_tree(&encoded(&apdu));
        assert!(!tree.label.contains("malformed"), "{name}: {}", tree.label);
    }
}

/// The BACnet/SC status seed reaches the value formatter's renderers for
/// those rows (#2852): each value's label is its decoded record, marked as
/// device text, and the peer's escapes are shown by their codes.
#[test]
fn the_sc_port_seed_reaches_the_status_renderers() {
    fn labels(field: &Field, out: &mut Vec<(String, bool)>) {
        out.push((field.label.clone(), field.device_text));
        for child in &field.children {
            labels(child, out);
        }
    }
    let mut seen = Vec::new();
    labels(&decode_apdu_tree(&encoded(&sc_port_ack())), &mut seen);
    for wanted in [
        "disconnected-with-errors: connect unspecified",
        "connected: connect unspecified, disconnect unspecified, peer 192.0.2.7:47808",
        "failed-to-connect: uri \"wss://peer\\u{1b}[2J.example\"",
        "connected: accepted",
        "error communication:node-duplicate-vmac",
        "result property:value-out-of-range, property sc-primary-hub-uri",
    ] {
        assert!(
            seen.iter()
                .any(|(label, device_text)| *device_text && label.contains(wanted)),
            "{wanted}: {seen:#?}"
        );
    }
    assert!(!seen.iter().any(|(label, _)| label.contains('\u{1b}')));
}

/// One selector in eight takes the repeat: those with all three of its
/// bits set.
#[test]
fn one_selector_in_eight_takes_the_repeat() {
    // Twice, no prefix, a one-octet chunk, nothing after.
    let rest = [0x00, 0x02, 0, 1, 0xAA];
    let repeats = (0..=u8::MAX)
        .filter(|&selector| {
            let input = [&[selector][..], &rest].concat();
            let (_, _, octets) = crate::split(&input).expect("a selector");
            octets.as_ref() == [0xAA, 0xAA]
        })
        .count();
    assert_eq!(repeats, 256 / 8);
}

/// A one-octet chunk repeats [`MAX_REPEATS`](crate::MAX_REPEATS) times,
/// past the walk's bound, even when the prefix and what follows take all
/// the rest of the longest input libFuzzer makes.
#[test]
fn a_one_octet_chunk_repeats_past_the_walks_bound() {
    let flags = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("flags/ops_decode"))
        .expect("the target's flags");
    let longest: usize = flags
        .lines()
        .find_map(|flag| flag.strip_prefix("-max_len="))
        .expect("a -max_len flag")
        .parse()
        .expect("a length");
    const { assert!(crate::MAX_REPEATS > MAX_TAG_TREE_NODES) };
    // The selector, the count, the prefix's length and 255 octets, and the
    // chunk's length and its octet; what follows fills the rest.
    let tail = longest - (1 + 2 + 1 + 255 + 1 + 1);
    let mut input = vec![crate::REPEAT, 0xFF, 0xFF, 255];
    input.extend([0xAA; 255]);
    input.extend([1, 0x00]);
    input.extend(std::iter::repeat_n(0xBB, tail));
    assert_eq!(input.len(), longest);
    let (_, _, expanded) = crate::split(&input).expect("a selector");
    assert_eq!(expanded.len(), 255 + crate::MAX_REPEATS + tail);
}

/// The labels from the top of `fields` down to the leaf where the tag walk
/// stopped at its bound on elements, if it did.
fn stop_path(fields: &[Field]) -> Option<Vec<&str>> {
    fields.iter().find_map(|field| {
        if field.label.starts_with("Tag walk stopped: more than") {
            return Some(vec![field.label.as_str()]);
        }
        let mut path = stop_path(&field.children)?;
        path.insert(0, field.label.as_str());
        Some(path)
    })
}

/// Every seed file, generated or not, runs the check clean.
#[test]
fn every_seed_passes() {
    let mut replayed = 0;
    for entry in fs::read_dir(directory()).expect("the seeds directory") {
        let path = entry.expect("a directory entry").path();
        crate::check(&fs::read(&path).expect("a seed input"));
        replayed += 1;
    }
    assert!(replayed > 0, "no seeds");
}
