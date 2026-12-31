//! What the Python node uses at construction and around its lifecycle
//! (#2617): the one validated `DeviceIdentity`, its Network Port entries,
//! the database a start builds from it, and the errors a call raises
//! outside a run.

use bacnet_types::error::RemoteError;
use std::net::Ipv4Addr;

use bacnet_endpoint::identity::{DeviceIdentity, build_database_with_extra};
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::object_profile::FileTagsPersistence;
use bacnet_types::enums::{ErrorClass, ErrorCode, Segmentation};
use pyo3::exceptions::PyValueError;
use pyo3::{PyErr, PyResult};

use crate::errors::to_py_err;

/// Parse an IPv4 string at construction time (ValueError before bind).
pub(crate) fn parse_ipv4(value: &str, field: &str) -> PyResult<Ipv4Addr> {
    value
        .parse()
        .map_err(|e| PyValueError::new_err(format!("invalid {field}: {e}")))
}

/// Read the `device_uuid` keyword: 16 bytes, and not all zero when the link
/// is BACnet/SC (`required`), which names the node by it.
pub(crate) fn parse_device_uuid(value: Vec<u8>, required: bool) -> PyResult<[u8; 16]> {
    let uuid: [u8; 16] = value
        .try_into()
        .map_err(|_| PyValueError::new_err("device_uuid must be exactly 16 bytes"))?;
    if required && uuid == [0; 16] {
        return Err(PyValueError::new_err("device_uuid must not be all zero"));
    }
    Ok(uuid)
}

/// Build the single validated DeviceIdentity (builder-time only).
///
/// All Encoding failures (instance range, receive ceiling, segmentation and
/// its segment timeout, duplicate ports) map to ValueError before any
/// bind/dial. No post-start mutation exists. The identity keeps its default
/// service list: the full server lists the services it executes in the
/// Device's Protocol_Services_Supported whatever the identity says (#2617).
/// `protocol_revision` is the constructor's keyword: off the ladder it is a
/// ValueError too (#2846).
pub(crate) fn build_identity(
    device_instance: u32,
    device_name: &str,
    vendor_id: u16,
    max_apdu: u16,
    segmentation: Segmentation,
    apdu_segment_timeout_ms: u64,
    device_uuid: [u8; 16],
    protocol_revision: i128,
) -> PyResult<DeviceIdentity> {
    let identity = DeviceIdentity::new(device_instance, vendor_id)
        .map_err(|e| PyValueError::new_err(e.to_string()))?
        .with_protocol_revision(crate::protocol_revision::parse(protocol_revision)?);
    let identity = identity
        .with_max_apdu(max_apdu)
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    let identity = identity
        .with_segmentation(segmentation)
        .with_apdu_segment_timeout_ms(apdu_segment_timeout_ms);
    // An unknown mode, or a zero segment timeout while segmenting, is the
    // identity's own refusal; four segment timeouts must also be a deadline
    // the clock can hold, as `BACnetServer` checks (#2617).
    identity
        .validate()
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    let representable = apdu_segment_timeout_ms
        .checked_mul(4)
        .and_then(|ms| std::time::Instant::now().checked_add(std::time::Duration::from_millis(ms)));
    if representable.is_none() {
        return Err(PyValueError::new_err(
            "apdu_segment_timeout_ms is too large: four of it must fit the clock",
        ));
    }
    let identity = identity.with_device_uuid(device_uuid);
    let identity = identity.with_name(device_name.to_string());
    Ok(identity)
}

/// Attach one Network-Port entry for SC with its profile (ValueError on
/// duplicates/range).
pub(crate) fn with_sc_port(
    identity: DeviceIdentity,
    instance: u32,
    network_number: u32,
    vmac: [u8; 6],
    profile: bacnet_objects::network_port::ScPortProfile,
) -> PyResult<DeviceIdentity> {
    let entry =
        bacnet_objects::device_identity::NetworkPortEntry::sc(instance, network_number, vmac)
            .with_sc_profile(profile);
    identity
        .with_network_port(entry)
        .map_err(|e| PyValueError::new_err(e.to_string()))
}

/// Build the database of the Device and its Network Ports from the one
/// identity.
///
/// A device name that a port's object has already is a ValueError, as
/// `BACnetServer` raises for any repeated name: `ObjectDatabase::add`
/// reports PROPERTY / DUPLICATE_NAME. With `device_storage`, the Device
/// keeps what peers write to it in that file (#2730); a file that can't be
/// read or loaded raises, naming the path.
pub(crate) fn build_database(
    identity: &DeviceIdentity,
    device_storage: Option<&FileTagsPersistence>,
) -> PyResult<ObjectDatabase> {
    let built = match device_storage {
        Some(storage) => bacnet_objects::device_identity::build_database_with_tags_persistence(
            identity,
            std::sync::Arc::new(storage.clone()),
            Vec::new(),
        ),
        None => build_database_with_extra(identity, Vec::new()),
    };
    built.map_err(|e| match &e {
        bacnet_types::error::Error::Remote(RemoteError::Error { class, code })
            if *class == ErrorClass::PROPERTY && *code == ErrorCode::DUPLICATE_NAME =>
        {
            PyValueError::new_err(format!("duplicate object name: {e}"))
        }
        _ => to_py_err(e),
    })
}

/// What a call that needs the running session raises before start and
/// after close (#2819): `BacnetStateError`, `state` `"not_running"`, since
/// a node starts again after its close.
pub(crate) fn not_running(message: &str) -> PyErr {
    crate::errors::lifecycle_error(bacnet_types::error::Lifecycle::NotRunning, message)
}

/// What a node's start or close failed with: a second start
/// (`BacnetStateError`), a start that a close cancelled, the start's or
/// stop's own error, or a worker that ended (`RuntimeError`).
pub(crate) fn node_error(error: super::lifecycle::LifecycleError<PyErr>) -> PyErr {
    use super::lifecycle::LifecycleError;
    match error {
        // A lifecycle refusal: BacnetStateError, `state` already_started
        // (#1833).
        LifecycleError::AlreadyStarted => crate::errors::lifecycle_error(
            bacnet_types::error::Lifecycle::AlreadyStarted,
            "node already started",
        ),
        LifecycleError::StartupCancelled => {
            pyo3::exceptions::PyRuntimeError::new_err("node startup cancelled by close")
        }
        LifecycleError::Operation(error) => error,
        LifecycleError::WorkerEnded => {
            pyo3::exceptions::PyRuntimeError::new_err("node lifecycle worker ended unexpectedly")
        }
    }
}

#[cfg(test)]
mod build_database_tests {
    use super::*;
    use pyo3::prelude::*;

    /// A device named as its own Network Port surfaces as a ValueError, from
    /// its typed protocol error, the only form it takes (#1833).
    #[test]
    fn a_device_named_as_its_port_is_a_value_error() {
        Python::initialize();
        let named = |name: String| {
            DeviceIdentity::new(1001, 42)
                .unwrap()
                .with_name(name)
                .with_bip_port(1, 0, Ipv4Addr::LOCALHOST, 0)
                .unwrap()
        };
        let port = named("a device".into()).network_ports()[0].object_name();
        let Err(error) = build_database(&named(port), None) else {
            panic!("the database must be refused");
        };
        Python::attach(|py| {
            assert!(error.is_instance_of::<PyValueError>(py), "{error}");
            assert!(
                error.to_string().contains("duplicate object name"),
                "{error}"
            );
        });
    }

    /// A second start is a lifecycle refusal: `BacnetStateError` with
    /// `state` "already_started" and the text alone (#1833).
    #[test]
    fn a_second_start_raises_the_state_error() {
        Python::initialize();
        let error = node_error(super::super::lifecycle::LifecycleError::<PyErr>::AlreadyStarted);
        Python::attach(|py| {
            let class = crate::errors::state_error_type(py).unwrap().bind(py);
            let value = error.value(py);
            assert!(value.get_type().is(class));
            assert_eq!(
                value.str().unwrap().to_str().unwrap(),
                "node already started"
            );
            let state: String = value.getattr("state").unwrap().extract().unwrap();
            assert_eq!(state, "already_started");
        });
    }
}
