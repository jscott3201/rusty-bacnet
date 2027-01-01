//! `BACnetNode.mstp(...)`'s link options (#1663) and what its roles do over
//! the link: extended frames, the echo and timing keywords, with the rules
//! `BACnetClient` and `BACnetServer` have (#1653), the read budget, the
//! server's policy and the client's B/IP and SC calls. The serial port is
//! injected, so nothing opens a device.

use std::sync::Arc;
use std::time::Duration;

use bacnet_encoding::apdu::Apdu;
use bacnet_encoding::primitives::encode_property_value;
use bacnet_services::cov::SubscribeCOVRequest;
use bacnet_services::read_property::{ReadPropertyACK, ReadPropertyRequest};
use bacnet_services::write_property::WritePropertyRequest;
use bacnet_transport::mstp::codec::FrameType;
use bacnet_transport::mstp::{Echo, LoopbackSerial, MstpConfig, SerialPort};
use bacnet_types::enums::{
    AbortReason, ConfirmedServiceChoice, ErrorClass, ErrorCode, ObjectType, PropertyIdentifier,
};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bytes::BytesMut;
use pyo3::prelude::*;
use pyo3::types::PyDict;

use super::mstp_tests::{ask, link_settings, node, run};
use super::test_serial::{TestSerial, peer_opener, request_frame};

const BEGIN: &str = "async def begin():\n    await node.start()\nasyncio.run(begin())\n";
const END: &str = "async def end():\n    await node.close()\nasyncio.run(end())\n";

/// What `BACnetNode.mstp({keywords})` raises: a ValueError's text.
fn value_error(keywords: &str) -> String {
    let globals = node("silent=True", None);
    run(
        &globals,
        &format!(
            r#"
refused = None
try:
    BACnetNode.mstp(device_instance=8010, serial_port="injected", mac=3, {keywords})
except ValueError as error:
    refused = str(error)
assert refused is not None, "the keywords were taken"
"#
        ),
    );
    Python::attach(|py| {
        let refused = globals.bind(py).get_item("refused").unwrap().unwrap();
        refused.extract().unwrap()
    })
}

fn object(object_type: ObjectType, instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(object_type, instance).unwrap()
}

/// The peer's ReadProperty of `property` of `object`.
fn read_frame(invoke_id: u8, object: ObjectIdentifier, property: PropertyIdentifier) -> Vec<u8> {
    let mut parameters = BytesMut::new();
    ReadPropertyRequest {
        object_identifier: object,
        property_identifier: property,
        property_array_index: None,
    }
    .encode(&mut parameters);
    request_frame(invoke_id, ConfirmedServiceChoice::READ_PROPERTY, parameters)
}

fn encoded(value: &PropertyValue) -> Vec<u8> {
    let mut encoded = BytesMut::new();
    encode_property_value(&mut encoded, value).unwrap();
    encoded.to_vec()
}

/// The timing keywords reach the link configuration the node is built with;
/// left out they keep `MstpConfig::default()`'s. A pad over 15 ms or a
/// timeout outside Clause 9.5.3's ranges is a ValueError naming the field,
/// at construction.
#[test]
fn timing_keywords_reach_the_link_and_are_checked() {
    let defaults = MstpConfig::default();
    let link = link_settings(&node("device_instance=8010", None));
    let link = link.config();
    assert_eq!(
        (
            link.transmit_latency_pad,
            link.usage_timeout,
            link.reply_timeout
        ),
        (
            defaults.transmit_latency_pad,
            defaults.usage_timeout,
            defaults.reply_timeout
        )
    );
    let (opener, _peer) = peer_opener();
    let settings = link_settings(&node(
        "device_instance=8010, transmit_latency_pad_ms=10, usage_timeout_ms=30, \
         reply_timeout_ms=290",
        Some(opener),
    ));
    let link = settings.config();
    assert_eq!(link.transmit_latency_pad, Duration::from_millis(10));
    assert_eq!(link.usage_timeout, Duration::from_millis(30));
    assert_eq!(link.reply_timeout, Duration::from_millis(290));
    // The node's builder hands the transport exactly that link.
    let transport = settings
        .open()
        .unwrap()
        .open_now(bacnet_endpoint::link::LinkNode::silent())
        .unwrap()
        .transport;
    assert_eq!(transport.config(), link);
    for (keywords, field) in [
        ("transmit_latency_pad_ms=16", "transmit_latency_pad"),
        ("usage_timeout_ms=36", "usage_timeout"),
        ("reply_timeout_ms=254", "reply_timeout"),
    ] {
        let message = value_error(keywords);
        assert!(message.contains(field), "{message}");
    }
}

/// By default the link runs standard frames, so `max_apdu` is held to 480;
/// `extended_frames=True` lifts the bound to 1476.
#[test]
fn extended_frames_lift_the_apdu_bound_to_1476() {
    let default = link_settings(&node("device_instance=8010, max_apdu=480", None));
    assert!(!default.config().extended_frames);
    assert_eq!(default.echo(), Echo::None);
    assert_eq!(default.capacity(), 480);

    let message = value_error("max_apdu=1476");
    assert!(message.contains("bound 480"), "{message}");
    assert!(message.contains("(extended_frames=True"), "{message}");

    let extended = link_settings(&node(
        "device_instance=8010, max_apdu=1476, extended_frames=True",
        None,
    ));
    assert!(extended.config().extended_frames);
    assert_eq!(extended.capacity(), 1476);
}

/// The echo keywords follow the client's and server's rules: off by
/// default, the transport's grace with `echo` alone, a grace of its own.
/// The port the node opens declares that echo. A zero grace, or any grace
/// without the echo, is a ValueError.
#[test]
fn echo_keywords_reach_the_opened_port_and_are_checked() {
    let grace = |ms| Echo::Full {
        grace: Duration::from_millis(ms),
    };
    for (keywords, expected) in [
        ("", Echo::None),
        ("echo=True", Echo::full()),
        ("echo=True, echo_grace_ms=25", grace(25)),
        ("echo=True, echo_grace_ms=60", grace(60)),
    ] {
        let link = link_settings(&node(
            &format!("device_instance=8010, {keywords}"),
            Some(Arc::new(|_| {
                let (serial, _peer) = LoopbackSerial::pair();
                Ok(TestSerial::Peer(serial))
            })),
        ));
        assert_eq!(link.echo(), expected, "{keywords}");
        assert_eq!(link.open_serial().unwrap().echo(), expected, "{keywords}");
    }
    for (keywords, expected) in [
        (
            "echo=True, echo_grace_ms=0",
            "echo_grace_ms must be at least 1",
        ),
        ("echo_grace_ms=0", "echo_grace_ms needs echo=True"),
        ("echo_grace_ms=25", "echo_grace_ms needs echo=True"),
    ] {
        assert_eq!(value_error(keywords), expected);
    }
}

/// With `extended_frames=True` and `max_apdu=1476`, the node answers a read
/// whose ComplexAck is far over 480 octets in an extended frame.
#[test]
fn an_extended_node_answers_a_long_read_in_an_extended_frame() {
    let (opener, peer) = peer_opener();
    let globals = node(
        "device_instance=8010, max_apdu=1476, extended_frames=True",
        Some(opener),
    );
    run(
        &globals,
        "node.server.add_analog_input(1, ('abcdefghijklmnopqrstuvwxyz' * 54)[:1400])\n",
    );
    run(&globals, BEGIN);
    let end = peer.lock().unwrap().take().expect("opened at the start");
    let ai1 = object(ObjectType::ANALOG_INPUT, 1);
    let (frame_type, answer) = ask(&end, &read_frame(9, ai1, PropertyIdentifier::OBJECT_NAME));
    run(&globals, END);
    assert_eq!(
        frame_type,
        FrameType::BACNET_EXTENDED_DATA_NOT_EXPECTING_REPLY
    );
    let Apdu::ComplexAck(ack) = answer else {
        panic!("expected a ComplexAck: {answer:?}");
    };
    assert_eq!(ack.invoke_id, 9);
    let read = ReadPropertyACK::decode(&ack.service_ack).unwrap();
    assert_eq!(read.property_identifier, PropertyIdentifier::OBJECT_NAME);
    assert!(read.property_value.len() > 1_400);
}

/// The node hands `rpm_max_result_elements` to its server (#1250): with a
/// limit of 2, Group 1's three rows are aborted with OUT_OF_RESOURCES and
/// Group 2's two rows are served.
#[test]
fn the_read_budget_bounds_a_groups_rows() {
    let (opener, peer) = peer_opener();
    let globals = node(
        "device_instance=8003, rpm_max_result_elements=2",
        Some(opener),
    );
    Python::attach(|py| {
        let globals = globals.bind(py);
        let device = object(ObjectType::DEVICE, 8003);
        globals
            .set_item(
                "device",
                crate::types::PyObjectIdentifier::from_rust(device),
            )
            .unwrap();
        for (name, inner) in [
            ("object_name", PropertyIdentifier::OBJECT_NAME),
            ("object_type", PropertyIdentifier::OBJECT_TYPE),
        ] {
            globals
                .set_item(name, crate::types::PyPropertyIdentifier { inner })
                .unwrap();
        }
    });
    run(
        &globals,
        r#"
node.server.add_group(1, "GRP-1", [(device, [(object_name, None), (object_type, None)])])
node.server.add_group(2, "GRP-2", [(device, [(object_name, None)])])
"#,
    );
    run(&globals, BEGIN);
    let end = peer.lock().unwrap().take().expect("opened at the start");
    let [over, within] = [1, 2].map(|instance| {
        let group = object(ObjectType::GROUP, instance);
        let invoke_id = instance as u8;
        ask(
            &end,
            &read_frame(invoke_id, group, PropertyIdentifier::PRESENT_VALUE),
        )
        .1
    });
    run(&globals, END);
    assert!(
        matches!(
            &over,
            Apdu::Abort(abort) if abort.abort_reason == AbortReason::OUT_OF_RESOURCES
        ),
        "{over:?}"
    );
    assert!(matches!(&within, Apdu::ComplexAck(_)), "{within:?}");
}

/// The node's client on a serial link refuses the B/IP and SC calls
/// plainly, and `status()` counts its seat.
#[test]
fn the_nodes_client_refuses_bip_and_sc_calls_on_mstp() {
    // The other end stays open for the test, so the link stays up.
    let (opener, _peer) = peer_opener();
    let globals = node("device_instance=8004", Some(opener));
    run(
        &globals,
        r#"
async def refused(call, kind):
    try:
        await call()
    except Exception as error:
        assert type(error).__name__ == kind, repr(error)
        return error
    raise AssertionError(f"{call} was not refused")
async def not_running():
    for call in (node.status, node.broadcast_i_am, node.client.who_is):
        error = await refused(call, "BacnetStateError")
        assert isinstance(error, RuntimeError) and error.state == "not_running", repr(error)
async def go():
    await not_running()
    await node.start()
    assert (await node.status())["client_seat_full_drops"] == 0
    await refused(lambda: node.client.read_bdt("127.0.0.1:47808"), "BacnetError")
    await refused(node.client.connection_status, "RuntimeError")
    await node.close()
    await not_running()
asyncio.run(go())
"#,
    );
}

/// The node's `mutation_policy` holds a raw-frame peer: `"read_only"`
/// denies its WriteProperty and acknowledges its SubscribeCOV, and
/// `"deny_all"` denies both. A local write through `node.server` is what
/// the peer reads, and after the close that call raises.
#[test]
fn the_servers_policy_holds_an_mstp_peer() {
    let ai1 = object(ObjectType::ANALOG_INPUT, 1);
    let subscribe = || {
        let mut parameters = BytesMut::new();
        SubscribeCOVRequest {
            subscriber_process_identifier: 1,
            monitored_object_identifier: ai1,
            issue_confirmed_notifications: Some(false),
            lifetime: Some(60),
        }
        .encode(&mut parameters)
        .unwrap();
        request_frame(4, ConfirmedServiceChoice::SUBSCRIBE_COV, parameters)
    };
    let write = || {
        let mut parameters = BytesMut::new();
        WritePropertyRequest {
            object_identifier: ai1,
            property_identifier: PropertyIdentifier::OUT_OF_SERVICE,
            property_array_index: None,
            property_value: encoded(&PropertyValue::Boolean(true)),
            priority: None,
        }
        .encode(&mut parameters)
        .unwrap();
        request_frame(5, ConfirmedServiceChoice::WRITE_PROPERTY, parameters)
    };
    let denied = |reply: Apdu, service: ConfirmedServiceChoice| match reply {
        Apdu::Error(error) => {
            assert_eq!(error.service_choice, service);
            assert_eq!(error.error_class, ErrorClass::SERVICES);
            assert_eq!(error.error_code, ErrorCode::SERVICE_REQUEST_DENIED);
        }
        reply => panic!("{service:?}: {reply:?}"),
    };
    for policy in ["read_only", "deny_all"] {
        let (opener, peer) = peer_opener();
        let globals = node(
            &format!("device_instance=8011, mutation_policy='{policy}'"),
            Some(opener),
        );
        set_seven(&globals);
        run(
            &globals,
            r#"
node.server.add_analog_input(1, "AI 1")
async def begin():
    await node.start()
    await node.server.set_present_value_local(ai1, seven)
asyncio.run(begin())
"#,
        );
        let end = peer.lock().unwrap().take().expect("opened at the start");
        let ask = |frame: Vec<u8>| ask(&end, &frame).1;
        // The write first: an acknowledged subscription sends its first
        // notification to the peer, which would come before a later answer.
        let read = ask(read_frame(6, ai1, PropertyIdentifier::PRESENT_VALUE));
        let wrote = ask(write());
        let subscribed = ask(subscribe());
        run(
            &globals,
            r#"
async def end():
    await node.close()
    try:
        await node.server.set_present_value_local(ai1, seven)
    except RuntimeError as error:
        assert error.state == "not_running", repr(error)
    else:
        raise AssertionError("a closed node's server ran a call")
asyncio.run(end())
"#,
        );
        let Apdu::ComplexAck(ack) = read else {
            panic!("ReadProperty: {read:?}");
        };
        let read = ReadPropertyACK::decode(&ack.service_ack).unwrap();
        assert_eq!(read.property_value, encoded(&PropertyValue::Real(7.0)));
        denied(wrote, ConfirmedServiceChoice::WRITE_PROPERTY);
        match (policy, subscribed) {
            ("read_only", Apdu::SimpleAck(ack)) => {
                assert_eq!(ack.invoke_id, 4);
                assert_eq!(ack.service_choice, ConfirmedServiceChoice::SUBSCRIBE_COV);
            }
            ("deny_all", reply) => denied(reply, ConfirmedServiceChoice::SUBSCRIBE_COV),
            (policy, reply) => panic!("{policy}: {reply:?}"),
        }
    }
}

/// Put `seven`, a REAL 7.0, in `globals`.
fn set_seven(globals: &Py<PyDict>) {
    Python::attach(|py| {
        let seven = crate::types::PyPropertyValue::from_rust(PropertyValue::Real(7.0));
        globals.bind(py).set_item("seven", seven).unwrap();
    });
}
