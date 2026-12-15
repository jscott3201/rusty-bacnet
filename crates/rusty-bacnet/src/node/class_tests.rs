//! A node's start that fails once it has taken `node.server`'s objects
//! (#2617): a build the Rust node refuses, and a client its last close
//! could not stop. Each gives the objects back and leaves the node
//! stopped, so a later start runs.

use pyo3::prelude::*;
use pyo3::types::PyDict;

use super::PyBACnetNode;

/// Run `script` with `globals`, failing the test on a Python error.
fn run(globals: &Py<PyDict>, script: &std::ffi::CStr) {
    Python::attach(|py| {
        if let Err(error) = py.run(script, Some(globals.bind(py)), None) {
            panic!("{error}");
        }
    });
}

/// Run `future` to its end on a runtime of its own.
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

/// A B/IP node on loopback as `instance`, with AI 1 added to its server:
/// the globals (`BACnetNode`, `node`, `ai1_again`, which raises unless the
/// server holds AI 1 already).
fn node_with_ai1(instance: u32) -> Py<PyDict> {
    Python::initialize();
    let globals = Python::attach(|py| {
        let globals = PyDict::new(py);
        globals
            .set_item("BACnetNode", py.get_type::<PyBACnetNode>())
            .unwrap();
        globals.set_item("instance", instance).unwrap();
        globals.unbind()
    });
    run(
        &globals,
        pyo3::ffi::c_str!(
            r#"
import asyncio
node = BACnetNode.bip(instance, interface="127.0.0.1", port=0, broadcast_address="127.0.0.1")
node.server.add_analog_input(1, "AI 1")
def ai1_held():
    """Whether node.server holds AI 1: adding it again is a duplicate."""
    try:
        node.server.add_analog_input(1, "AI 1")
    except ValueError as error:
        assert "duplicate" in str(error), repr(error)
        return True
    return False
"#
        ),
    );
    globals
}

/// A build the Rust node refuses, after the start has put the objects in
/// its database, hands the database back, and the server takes the
/// objects back from it (`Prepare::run`).
#[test]
fn a_build_the_rust_node_refuses_gives_the_objects_back() {
    let globals = node_with_ai1(2701);
    let prepare = Python::attach(|py| {
        let node = globals.bind(py).get_item("node").unwrap().unwrap();
        let node = node.cast::<PyBACnetNode>().unwrap();
        let mut prepare = node.get().start_future(py, false).unwrap();
        // The constructor refuses a zero queue; the Rust node's build
        // refuses it too, with the database in hand.
        prepare.config.requests.queue_capacity = 0;
        prepare
    });
    let Err(refused) = block_on(prepare.run()) else {
        panic!("the build took a zero queue capacity");
    };
    assert!(refused.to_string().contains("queue capacity"), "{refused}");
    run(&globals, pyo3::ffi::c_str!("assert ai1_held()"));
}

/// A start reads `node.server`'s Audit configuration when it takes the
/// objects, which the worker does after `start()` has returned: a call in
/// between applies to the run, and a call after the take is refused until
/// the start ends.
#[test]
fn a_start_reads_the_audit_configuration_when_it_takes_the_objects() {
    let globals = node_with_ai1(2703);
    let plan = Python::attach(|py| {
        let device = bacnet_types::primitives::ObjectIdentifier::new(
            bacnet_types::enums::ObjectType::DEVICE,
            9,
        )
        .unwrap();
        let globals = globals.bind(py);
        globals
            .set_item(
                "device_9",
                crate::types::PyObjectIdentifier::from_rust(device),
            )
            .unwrap();
        let node = globals.get_item("node").unwrap().unwrap();
        let node = node.cast::<PyBACnetNode>().unwrap();
        node.get().start_future(py, false).unwrap().plan.unwrap()
    });
    run(
        &globals,
        pyo3::ffi::c_str!(
            r#"
def configure():
    node.server.configure_audit_recipient({"kind": "device", "object_identifier": device_9})
configure()
"#
        ),
    );
    let taken = plan.take(|_| Ok(())).unwrap();
    let Some(bacnet_types::constructed::BACnetRecipient::Device(device)) = taken.recipient() else {
        panic!("the start left out the recipient configured before its take");
    };
    assert_eq!(device.instance_number(), 9);
    run(
        &globals,
        pyo3::ffi::c_str!(
            r#"
try:
    configure()
except RuntimeError as error:
    assert "while start() is in progress" in str(error), repr(error)
else:
    raise AssertionError("a call after the take was taken")
"#
        ),
    );
    // A start that ends before it runs gives the objects back, and the
    // configuration calls work again.
    drop(taken);
    run(
        &globals,
        pyo3::ffi::c_str!("assert ai1_held()\nconfigure()"),
    );
}

/// What the injected client stop failures say.
const STUCK: &str = "the link would not stop";

/// The node's client state.
fn client_state(globals: &Py<PyDict>) -> crate::client::ClientInner {
    Python::attach(|py| {
        let node = globals.bind(py).get_item("node").unwrap().unwrap();
        let client = node.getattr("client").unwrap();
        client
            .cast::<crate::client::BACnetClient>()
            .unwrap()
            .borrow()
            .state()
    })
}

/// A close whose client stop fails leaves the client to the next start,
/// which stops it first. Should that stop fail again, the start fails
/// once the Rust node runs: it stops the node, the server takes its
/// objects back, and a later start runs.
#[test]
fn a_client_the_last_close_could_not_stop_is_stopped_by_the_next_start() {
    let globals = node_with_ai1(2702);
    run(
        &globals,
        pyo3::ffi::c_str!(
            r#"
async def starting():
    await node.start()
asyncio.run(starting())
"#
        ),
    );
    let state = client_state(&globals);
    block_on(state.fail_next_stop_for_test(STUCK));
    run(
        &globals,
        pyo3::ffi::c_str!(
            r#"
async def closing():
    try:
        await node.close()
    except RuntimeError as error:
        assert "the link would not stop" in str(error), repr(error)
    else:
        raise AssertionError("the close hid the failure")
asyncio.run(closing())
assert not ai1_held()
"#
        ),
    );
    block_on(state.fail_next_stop_for_test(STUCK));
    run(
        &globals,
        pyo3::ffi::c_str!(
            r#"
async def refused_start():
    try:
        await node.start()
    except RuntimeError as error:
        assert "failed again at this start" in str(error), repr(error)
        assert "the link would not stop" in str(error), repr(error)
    else:
        raise AssertionError("the start seated a client that would not stop")
asyncio.run(refused_start())
# The objects are back, and the node is stopped: the next start stops the
# client, serves them and reads through its client.
assert ai1_held()
async def restart():
    await node.start()
    try:
        assert (await node.status())["device_instance"] == instance
        address = await node.local_address()
        assert address.startswith("127.0.0.1:"), address
    finally:
        await node.close()
asyncio.run(restart())
"#
        ),
    );
}
