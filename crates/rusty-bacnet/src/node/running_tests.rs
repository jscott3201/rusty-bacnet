//! A node's run through the Python wrapper (#2617): a close whose client
//! won't stop still releases the link, and `node.server`'s calls, which
//! each borrow the running server through the session lock: a close and a
//! call in flight, and a call while another thread holds the interpreter.
//! A seated client's stop does not fail on its own (#2637), so the failure
//! is injected.

use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use pyo3::prelude::*;
use pyo3::types::PyDict;

use crate::node::PyBACnetNode;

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

/// Start a B/IP node as `instance` with AI 1 at 4.0: the globals
/// (`BACnetNode`, `node`, and the node's UDP `port`).
fn started_node(instance: u32) -> Py<PyDict> {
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
async def begin():
    global node, port
    node = BACnetNode.bip(instance, interface="127.0.0.1", port=0, broadcast_address="127.0.0.1")
    node.server.add_analog_input(1, "AI 1", present_value=4.0)
    await node.start()
    port = int((await node.local_address()).rsplit(":", 1)[1])
asyncio.run(begin())
"#
        ),
    );
    globals
}

/// The host the calls of `globals`' `node.server` go through.
fn server_host(globals: &Py<PyDict>) -> crate::server::ServerHost {
    Python::attach(|py| {
        let node = globals.bind(py).get_item("node").unwrap().unwrap();
        let server = node.getattr("server").unwrap();
        server
            .cast::<crate::server::BACnetServer>()
            .unwrap()
            .borrow()
            .host_for_test()
            .clone()
    })
}

/// A close whose client fails to stop still stops the node and releases
/// its link, and says the client failed: another node binds the same port.
#[test]
fn a_close_whose_client_fails_to_stop_still_releases_the_link() {
    let globals = started_node(2617);
    let state = Python::attach(|py| {
        let node = globals.bind(py).get_item("node").unwrap().unwrap();
        let client = node.getattr("client").unwrap();
        let client = client.cast::<crate::client::BACnetClient>().unwrap();
        client.borrow().state()
    });
    block_on(state.fail_next_stop_for_test("the link would not stop"));
    run(
        &globals,
        pyo3::ffi::c_str!(
            r#"
async def closing():
    try:
        await node.close()
    except RuntimeError as error:
        assert "the link is stopped and released" in str(error), repr(error)
        assert "the link would not stop" in str(error), repr(error)
        # A stop's own failure, not a state refusal: plain RuntimeError.
        assert type(error) is RuntimeError, repr(error)
    else:
        raise AssertionError("the close hid the failure")
    again = BACnetNode.bip(2618, interface="127.0.0.1", port=port, broadcast_address="127.0.0.1")
    await again.start()
    await again.close()
asyncio.run(closing())
"#
        ),
    );
}

/// Close the node `started_node` started.
fn close_node(globals: &Py<PyDict>) {
    run(
        globals,
        pyo3::ffi::c_str!(
            "import asyncio\nasync def end():\n    await node.close()\nasyncio.run(end())\n"
        ),
    );
}

fn ai1() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap()
}

/// AI 1's Present_Value, read through `host` as a server call reads it.
async fn read_ai1(host: &crate::server::ServerHost) -> PyResult<PropertyValue> {
    let guard = host.read().await;
    let server = guard.server()?;
    server
        .read_local(&ai1(), PropertyIdentifier::PRESENT_VALUE, None)
        .await
        .map_err(crate::errors::to_py_err)
}

/// Wait up to ten seconds for `thread`, failing the test past that: a
/// thread that never ends is the deadlock these tests look for.
fn join_within<T>(thread: std::thread::JoinHandle<T>, what: &str) -> T {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !thread.is_finished() {
        assert!(
            std::time::Instant::now() < deadline,
            "{what} never finished"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    thread.join().unwrap()
}

/// A server call and the node's close race without a deadlock
/// (#2617): the close waits for the call in flight, as a standalone
/// server's `stop()` does, then stops the server, and the next call raises
/// at once rather than waiting.
#[test]
fn a_close_waits_for_a_server_call_in_flight_and_the_next_call_raises() {
    let globals = started_node(2619);
    let host = server_host(&globals);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    // A call in flight: it holds its guard, and reads.
    let in_flight = runtime.block_on(host.read());
    assert!(in_flight.server().is_ok());
    let closing = std::thread::spawn({
        let globals = Python::attach(|py| globals.clone_ref(py));
        move || close_node(&globals)
    });
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(
        !closing.is_finished(),
        "the close waits for the call in flight"
    );
    // The call in flight keeps its server while the close waits.
    let value = runtime
        .block_on(in_flight.server().unwrap().read_local(
            &ai1(),
            PropertyIdentifier::PRESENT_VALUE,
            None,
        ))
        .unwrap();
    assert_eq!(value, PropertyValue::Real(4.0));
    drop(in_flight);
    join_within(closing, "the close");
    let error = runtime.block_on(read_ai1(&host)).unwrap_err();
    Python::attach(|py| {
        assert!(error.is_instance_of::<pyo3::exceptions::PyRuntimeError>(py));
        assert!(
            error.to_string().contains("the node is not running"),
            "{error}"
        );
        // The node can start again (#2819).
        let state: String = error.value(py).getattr("state").unwrap().extract().unwrap();
        assert_eq!(state, "not_running");
    });
}

/// A server call touches no Python (#2617): it runs to its end on another
/// thread while this one holds the interpreter; only the bindings'
/// conversion of its result attaches. A call that waited for the
/// interpreter would never finish here.
#[test]
fn a_server_call_runs_while_another_thread_holds_the_interpreter() {
    let globals = started_node(2620);
    let host = server_host(&globals);
    Python::attach(|_py| {
        let call = std::thread::spawn({
            let host = host.clone();
            move || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(read_ai1(&host))
                    .map_err(drop)
            }
        });
        assert_eq!(
            join_within(call, "the server call"),
            Ok(PropertyValue::Real(4.0))
        );
    });
    close_node(&globals);
}
