//! The Python form of a BACnet/SC Network Port's status rows (#2852): its
//! hub connections, the connections its hub function accepted, its direct
//! connections, the requests it refused, and a port's health.
//!
//! Each is a dict with every key present, the `TypedDict`s
//! `rusty_bacnet.pyi` names. A connection's state is its name
//! (`"connected"`) or, for a value the enumeration doesn't name, its number;
//! a time is a `BACnetDateTime` pair, 255s where unspecified; an error is
//! `(ErrorClass, ErrorCode)`; a VMAC and a UUID are the octets as `bytes`,
//! as `ScHub` takes them. The strings are the device's own, uncut: unlike
//! the CLI, which cuts and quotes them for a terminal, a Python program gets
//! the value read.

use bacnet_types::constructed::{
    BACnetHealth, BACnetSCDirectConnection, BACnetSCFailedConnectionRequest, BACnetSCHubConnection,
    BACnetSCHubFunctionConnection,
};
use bacnet_types::enums::{ErrorClass, ErrorCode, ScConnectionState};
use bacnet_types::primitives::{Date, Time};
use pyo3::IntoPyObjectExt;
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict};

use super::constructed_py::host_n_port_text;
use super::date::date_value;
use super::timestamp::time_value;
use super::{IntEnumValue, PyPropertyIdentifier};

/// A connection's state by name, or its number when the enumeration
/// doesn't name it.
fn state_to_py(py: Python<'_>, state: ScConnectionState) -> PyResult<Py<PyAny>> {
    let name = match state {
        ScConnectionState::NOT_CONNECTED => "not_connected",
        ScConnectionState::CONNECTED => "connected",
        ScConnectionState::DISCONNECTED_WITH_ERRORS => "disconnected_with_errors",
        ScConnectionState::FAILED_TO_CONNECT => "failed_to_connect",
        other => return other.to_raw().into_py_any(py),
    };
    name.into_py_any(py)
}

type DateTimeValue = ((u16, u8, u8, u8), (u8, u8, u8, u8));

fn date_time((date, time): &(Date, Time)) -> DateTimeValue {
    (date_value(date), time_value(time))
}

fn error(
    error: Option<(ErrorClass, ErrorCode)>,
) -> Option<(IntEnumValue<ErrorClass>, IntEnumValue<ErrorCode>)> {
    error.map(|(class, code)| (IntEnumValue(class), IntEnumValue(code)))
}

/// The keys every connection record has: its state and both times.
fn connection<'py>(
    py: Python<'py>,
    state: ScConnectionState,
    connect: &(Date, Time),
    disconnect: &(Date, Time),
) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("connection_state", state_to_py(py, state)?)?;
    dict.set_item("connect_timestamp", date_time(connect))?;
    dict.set_item("disconnect_timestamp", date_time(disconnect))?;
    Ok(dict)
}

/// SC_Primary_Hub_Connection_Status or SC_Failover_Hub_Connection_Status,
/// the `ScHubConnection` mapping.
pub(super) fn hub_connection_to_py<'py>(
    py: Python<'py>,
    value: &BACnetSCHubConnection,
) -> PyResult<Bound<'py, PyDict>> {
    let dict = connection(
        py,
        value.connection_state,
        &value.connect_timestamp,
        &value.disconnect_timestamp,
    )?;
    dict.set_item("error", error(value.error))?;
    dict.set_item("error_details", value.error_details.as_deref())?;
    Ok(dict)
}

/// One element of SC_Hub_Function_Connection_Status, the
/// `ScHubFunctionConnection` mapping.
pub(super) fn hub_function_connection_to_py<'py>(
    py: Python<'py>,
    value: &BACnetSCHubFunctionConnection,
) -> PyResult<Bound<'py, PyDict>> {
    let dict = connection(
        py,
        value.connection_state,
        &value.connect_timestamp,
        &value.disconnect_timestamp,
    )?;
    dict.set_item("peer_address", host_n_port_text(&value.peer_address))?;
    dict.set_item("peer_vmac", PyBytes::new(py, &value.peer_vmac))?;
    dict.set_item("peer_uuid", PyBytes::new(py, &value.peer_uuid))?;
    dict.set_item("error", error(value.error))?;
    dict.set_item("error_details", value.error_details.as_deref())?;
    Ok(dict)
}

/// One element of SC_Direct_Connect_Connection_Status, the
/// `ScDirectConnection` mapping. `uri` is empty for a connection the port
/// accepted.
pub(super) fn direct_connection_to_py<'py>(
    py: Python<'py>,
    value: &BACnetSCDirectConnection,
) -> PyResult<Bound<'py, PyDict>> {
    let dict = connection(
        py,
        value.connection_state,
        &value.connect_timestamp,
        &value.disconnect_timestamp,
    )?;
    dict.set_item("uri", value.uri.as_str())?;
    dict.set_item(
        "peer_address",
        value.peer_address.as_ref().and_then(host_n_port_text),
    )?;
    dict.set_item(
        "peer_vmac",
        value.peer_vmac.map(|vmac| PyBytes::new(py, &vmac)),
    )?;
    dict.set_item(
        "peer_uuid",
        value.peer_uuid.map(|uuid| PyBytes::new(py, &uuid)),
    )?;
    dict.set_item("error", error(value.error))?;
    dict.set_item("error_details", value.error_details.as_deref())?;
    Ok(dict)
}

/// One element of SC_Failed_Connection_Requests, the
/// `ScFailedConnectionRequest` mapping.
pub(super) fn failed_request_to_py<'py>(
    py: Python<'py>,
    value: &BACnetSCFailedConnectionRequest,
) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("timestamp", date_time(&value.timestamp))?;
    dict.set_item("peer_address", host_n_port_text(&value.peer_address))?;
    dict.set_item(
        "peer_vmac",
        value.peer_vmac.map(|vmac| PyBytes::new(py, &vmac)),
    )?;
    dict.set_item(
        "peer_uuid",
        value.peer_uuid.map(|uuid| PyBytes::new(py, &uuid)),
    )?;
    dict.set_item("error", error(Some(value.error)))?;
    dict.set_item("error_details", value.error_details.as_deref())?;
    Ok(dict)
}

/// Current_Health or Command_Validation_Result, the `Health` mapping.
pub(super) fn health_to_py<'py>(
    py: Python<'py>,
    value: &BACnetHealth,
) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("timestamp", date_time(&value.timestamp))?;
    dict.set_item("result", error(Some(value.result)))?;
    dict.set_item(
        "property",
        value.property.map(|inner| PyPropertyIdentifier { inner }),
    )?;
    dict.set_item("details", value.details.as_deref())?;
    Ok(dict)
}
