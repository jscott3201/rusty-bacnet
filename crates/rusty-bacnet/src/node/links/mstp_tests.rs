//! `BACnetNode.mstp(...)` over an injected serial port (#2617): what a
//! raw-frame peer may do by default and under a read-only policy, the
//! serial port's opens and its release, and `max_apdu`'s link limit.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bacnet_encoding::apdu::{Apdu, decode_apdu};
use bacnet_encoding::npdu::decode_npdu;
use bacnet_encoding::primitives::encode_property_value;
use bacnet_services::write_property::WritePropertyRequest;
use bacnet_transport::mstp::{Echo, LoopbackSerial};
use bacnet_types::enums::{
    ConfirmedServiceChoice, ErrorClass, ErrorCode, ObjectType, PropertyIdentifier,
};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bytes::BytesMut;
use pyo3::prelude::*;
use pyo3::types::PyDict;

use super::NodeLink;
use super::test_serial::{
    SerialOpener, TestSerial, TrackedSerial, answer_to_peer, peer_opener, request_frame,
};
use crate::node::class::PyBACnetNode;

/// Run `script` with `globals`, failing the test on a Python error.
fn run(globals: &Py<PyDict>, script: &str) {
    let script = std::ffi::CString::new(script).unwrap();
    Python::attach(|py| {
        if let Err(error) = py.run(&script, Some(globals.bind(py)), None) {
            panic!("{error}");
        }
    });
}

/// A node as station 3, made by `BACnetNode.mstp({keywords})`, whose serial
/// ports `opener` opens: the globals (`node`, `asyncio`, the class and the
/// enumerations the tests name).
fn node(keywords: &str, opener: Option<SerialOpener>) -> Py<PyDict> {
    Python::initialize();
    let globals = Python::attach(|py| {
        let globals = PyDict::new(py);
        globals
            .set_item("BACnetNode", py.get_type::<PyBACnetNode>())
            .unwrap();
        globals
            .set_item("ai1", identifier(ObjectType::ANALOG_INPUT))
            .unwrap();
        globals
            .set_item("reporter", identifier(ObjectType::AUDIT_REPORTER))
            .unwrap();
        globals.unbind()
    });
    run(
        &globals,
        &format!(
            "import asyncio\n\
             node = BACnetNode.mstp(serial_port='injected', mac=3, {keywords})\n"
        ),
    );
    if let Some(opener) = opener {
        with_node(&globals, |node| {
            let NodeLink::Mstp(link) = &node.config.link else {
                panic!("not an MS/TP node");
            };
            link.inject_serial(opener);
        });
    }
    globals
}

fn identifier(object_type: ObjectType) -> crate::types::PyObjectIdentifier {
    crate::types::PyObjectIdentifier::from_rust(ObjectIdentifier::new(object_type, 1).unwrap())
}

fn with_node<R>(globals: &Py<PyDict>, read: impl FnOnce(&PyBACnetNode) -> R) -> R {
    Python::attach(|py| {
        let node = globals.bind(py).get_item("node").unwrap().unwrap();
        read(node.cast::<PyBACnetNode>().unwrap().get())
    })
}

/// An opener that counts the ports it opened, and those still open.
fn counting_opener() -> (SerialOpener, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let (opens, live) = (Arc::<AtomicUsize>::default(), Arc::<AtomicUsize>::default());
    let opener: SerialOpener = Arc::new({
        let (opens, live) = (Arc::clone(&opens), Arc::clone(&live));
        move |_| {
            opens.fetch_add(1, Ordering::SeqCst);
            live.fetch_add(1, Ordering::SeqCst);
            let (serial, peer) = LoopbackSerial::pair();
            Ok(TestSerial::Injected(Box::new(TrackedSerial {
                serial,
                _peer: peer,
                live: Arc::clone(&live),
                echo: Echo::None,
            })))
        }
    });
    (opener, opens, live)
}

/// The peer's WriteProperty of AI 1's Out_Of_Service, and the node's answer.
fn write_out_of_service(peer: &LoopbackSerial) -> Apdu {
    let mut value = BytesMut::new();
    encode_property_value(&mut value, &PropertyValue::Boolean(true)).unwrap();
    let mut parameters = BytesMut::new();
    WritePropertyRequest {
        object_identifier: ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap(),
        property_identifier: PropertyIdentifier::OUT_OF_SERVICE,
        property_array_index: None,
        property_value: value.to_vec(),
        priority: None,
    }
    .encode(&mut parameters)
    .unwrap();
    let frame = request_frame(5, ConfirmedServiceChoice::WRITE_PROPERTY, parameters);
    let (_, npdu) = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            use bacnet_transport::mstp::SerialPort;
            peer.write(&frame).await.unwrap();
            answer_to_peer(peer).await
        });
    decode_apdu(decode_npdu(npdu.into()).unwrap().payload).unwrap()
}

/// The server is `BACnetServer()`'s: a peer's write is taken by default,
/// and denied under `mutation_policy="read_only"`, on the first run and,
/// with the objects added again, on the next.
#[test]
fn a_peers_write_is_taken_by_default_and_denied_read_only() {
    for (keywords, taken) in [("", true), ("mutation_policy='read_only'", false)] {
        let (opener, peer) = peer_opener();
        let globals = node(&format!("device_instance=2717, {keywords}"), Some(opener));
        for run_number in 1..=2 {
            run(
                &globals,
                r#"
async def begin():
    node.server.add_analog_input(1, "AI 1")
    await node.start()
    assert await node.local_address() == "3"
    status = await node.status()
    assert (status["transport"], status["local_address"]) == ("mstp", "3"), status
    assert status["max_apdu"] == 480, status
asyncio.run(begin())
"#,
            );
            let end = peer.lock().unwrap().take().expect("opened at the start");
            let answer = write_out_of_service(&end);
            run(
                &globals,
                "async def end():\n    await node.close()\nasyncio.run(end())\n",
            );
            match answer {
                Apdu::SimpleAck(ack) if taken => {
                    assert_eq!(ack.service_choice, ConfirmedServiceChoice::WRITE_PROPERTY);
                }
                Apdu::Error(error) if !taken => assert_eq!(
                    (error.error_class, error.error_code),
                    (ErrorClass::SERVICES, ErrorCode::SERVICE_REQUEST_DENIED)
                ),
                answer => panic!("run {run_number}, taken {taken}: {answer:?}"),
            }
        }
    }
}

/// The serial port opens at each start, never at construction, and a close
/// lets go of it.
#[test]
fn the_serial_port_opens_at_each_start_and_a_close_releases_it() {
    for keywords in ["device_instance=2718", "silent=True"] {
        let (opener, opens, live) = counting_opener();
        let globals = node(keywords, Some(opener));
        let counts = || (opens.load(Ordering::SeqCst), live.load(Ordering::SeqCst));
        assert_eq!(counts(), (0, 0), "{keywords}");
        for run_number in 1..=2 {
            run(
                &globals,
                "async def begin():\n    await node.start()\nasyncio.run(begin())\n",
            );
            assert_eq!(counts(), (run_number, 1), "{keywords}");
            run(
                &globals,
                "async def end():\n    await node.close()\nasyncio.run(end())\n",
            );
            assert_eq!(counts(), (run_number, 0), "{keywords}");
        }
    }
}

/// A start refused before the link opens, for the server's configuration,
/// opens no serial port; one the Rust node refuses once the port is open
/// closes it. Both give the objects back.
#[test]
fn a_refused_start_gives_the_objects_back_and_releases_the_serial_port() {
    for (script, refusal, opened) in [
        // Two recipients for one Device: refused before the link opens.
        (
            "node.server.add_audit_reporter(1, 'Source')\n\
             node.server.configure_audit_recipient(to_device_9)\n",
            "one Audit recipient",
            0,
        ),
        // The source Audit Reporter was never added: refused over the link.
        ("", "AUDIT_REPORTER", 1),
    ] {
        let (opener, opens, live) = counting_opener();
        let globals = node("silent=True", None);
        Python::attach(|py| {
            let device = ObjectIdentifier::new(ObjectType::DEVICE, 9).unwrap();
            globals
                .bind(py)
                .set_item(
                    "device_9",
                    crate::types::PyObjectIdentifier::from_rust(device),
                )
                .unwrap();
        });
        run(
            &globals,
            "to_device_9 = {'kind': 'device', 'object_identifier': device_9}\n\
             node = BACnetNode.mstp(2719, serial_port='injected', mac=3, \
             mutation_policy='read_only', source_audit_reporter=reporter, \
             audit_recipient=to_device_9)\n\
             node.server.add_analog_input(1, 'AI 1')\n",
        );
        with_node(&globals, |node| {
            let NodeLink::Mstp(link) = &node.config.link else {
                panic!("not an MS/TP node");
            };
            link.inject_serial(opener);
        });
        run(&globals, script);
        run(
            &globals,
            &format!(
                r#"
async def refused():
    try:
        await node.start()
    except Exception as error:
        text = str(error).upper().replace(" ", "_").replace("-", "_")
        assert "{refusal}".upper().replace(" ", "_") in text, repr(error)
    else:
        raise AssertionError("the start was taken")
asyncio.run(refused())
try:
    node.server.add_analog_input(1, "AI 1")
except ValueError as error:
    assert "duplicate" in str(error), repr(error)
else:
    raise AssertionError("the objects were not given back")
"#
            ),
        );
        assert_eq!(opens.load(Ordering::SeqCst), opened, "{refusal}");
        assert_eq!(live.load(Ordering::SeqCst), 0, "{refusal}");
    }
}

/// `max_apdu` left out is the link's own limit: 480 with standard frames,
/// 1476 with extended ones, on a node with a Device and a silent one.
#[test]
fn max_apdu_left_out_is_the_links_limit() {
    for (keywords, expected) in [
        ("", 480),
        ("extended_frames=True", 1476),
        ("max_apdu=206", 206),
        ("max_apdu=1476, extended_frames=True", 1476),
    ] {
        let globals = node(&format!("device_instance=1, {keywords}"), None);
        with_node(&globals, |node| {
            let device = node.config.device.as_ref().unwrap();
            assert_eq!(device.identity.max_apdu_length(), expected, "{keywords}");
        });
        let globals = node(&format!("silent=True, {keywords}"), None);
        with_node(&globals, |node| {
            assert_eq!(node.config.requests.max_apdu, expected, "{keywords}");
        });
    }
}
