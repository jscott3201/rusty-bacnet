//! Python bindings for rusty-bacnet via PyO3.

// Each #[pyo3(signature = ...)] method mirrors its Python keyword arguments, so
// argument count is part of the Python API; a Rust parameter struct would
// change what Python callers write (#902).
#![allow(clippy::too_many_arguments)]
#![forbid(unsafe_code)]
// Headroom under rustc's recursion limit (#2637). Proving that a Python
// call's future is `Send` (or `Unpin`) walks every future it awaits, down
// through bacnet-ops and bacnet-client to a link's send, and a change in
// any crate below can make that walk deeper: the overflow (E0275) then
// shows only in this crate's builds, and points at the call, not the
// change. Debug builds (CI's clippy, tests and maturin build) take a lower
// limit, so they fail while 8 of the default 128 is still left; release
// builds, the wheels and the sdist keep the default.
//
// Need: 99 (98 fails), measured 2026-12-07 on macOS arm64 with rustc
// 1.99.0 by `cargo clippy -p rusty-bacnet --all-targets`; Linux and
// Windows not measured. The deepest walk is a `PointIterator` batch
// (`high_level::walk`) down to a BACnet/SC direct dial. It was 118, a
// Device call's station lookup, until `make` in `high_level::device`
// put that lookup behind a trait object (#3026).
//
// When this fails, put a future in the chain behind `Pin<Box<dyn Future
// + Send>>`, as that `make` does, rather than raise the number: the proof
// starts again at the trait object. `Box::pin` alone keeps the future's
// type and makes the walk longer, not shorter. To measure the need, lower
// the number until the build fails.
#![cfg_attr(debug_assertions, recursion_limit = "120")]

use pyo3::prelude::*;

mod algorithm_keywords;
mod app_transport;
mod bip_options;
mod client;
mod discovery;
mod endpoint;
mod errors;
mod event_stream;
mod export_223;
mod frame_decode;
mod frame_tree;
mod frames;
mod group_members;
mod high_level;
mod hub;
mod hub_bindings;
mod i_am_arrivals;
mod load_shedder;
mod log_records;
mod logging_bridge;
mod mstp_py;
mod mutation_policy;
mod node;
mod object_audit_policy;
mod object_options;
mod point_registration;
mod protocol_revision;
mod py_async;
mod read_range;
mod registration_dicts;
mod reinitialize;
mod routed_paths;
mod router;
mod sc_events;
mod sc_identity;
mod sc_inspection;
mod sc_npdu;
mod sc_peer;
mod sc_port;
mod sc_reconnect;
mod server;
mod tls;
mod types;

/// Project a unit-only async success to Python None, after the operation future
/// (and its Rust guards) has finished. PyO3's IntoPyObject maps Rust () to tuple(),
/// unlike synchronous pymethod unit returns. Preserve the original PyErr on failure.
async fn unit_result(
    future: impl std::future::Future<Output = PyResult<()>>,
) -> PyResult<Py<PyAny>> {
    future.await?;
    py_async::attach(|py| Ok(py.None()))
}

/// The `rusty_bacnet` Python module.
#[pymodule]
fn rusty_bacnet(m: &Bound<'_, PyModule>) -> PyResult<()> {
    // `logging` first, so that its atexit shutdown runs after the gate's hook.
    logging_bridge::import_logging(m.py())?;
    // Keep binding threads out of the interpreter once it starts exiting (#1002).
    py_async::register(m)?;
    // Forward the stack's tracing events to `logging` (#1724), and flush them
    // at exit before the gate closes.
    logging_bridge::register(m)?;

    // Register exception types
    errors::register(m)?;

    // Register type wrappers
    types::register(m)?;

    // Register client and server classes
    m.add_class::<client::BACnetClient>()?;
    m.add_class::<server::BACnetServer>()?;
    m.add_class::<node::PyBACnetNode>()?;
    m.add_class::<hub::PyScHub>()?;
    m.add_class::<hub_bindings::PyScHubCertificateBinding>()?;
    m.add_class::<bip_options::PyForeignDevice>()?;
    m.add_class::<bip_options::PyBbmd>()?;
    m.add_class::<bip_options::PyMulticast>()?;
    m.add_class::<sc_reconnect::PyScReconnect>()?;
    sc_peer::register(m)?;
    sc_events::register(m)?;
    frames::register(m)?;
    frame_decode::register(m)?;
    frame_tree::register(m)?;
    i_am_arrivals::register(m)?;
    discovery::register(m)?;
    routed_paths::register(m)?;
    export_223::register(m)?;
    high_level::register(m)?;
    sc_inspection::register(m)?;
    endpoint::register(m)?;
    router::register(m)?;
    reinitialize::register(m)?;
    load_shedder::register(m)?;
    mutation_policy::register(m)?;
    sc_port::register(m)?;
    m.add_function(wrap_pyfunction!(mstp_py::list_serial_ports, m)?)?;
    m.add_function(wrap_pyfunction!(log_records::decode_log_records, m)?)?;

    Ok(())
}
