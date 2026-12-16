//! What the Python node and the endpoint classes share at construction and
//! around their lifecycle (#2617): the one validated `DeviceIdentity`, its
//! Network Port entries, the database a start builds from it, and the
//! errors a call raises outside a run.

use bacnet_types::error::RemoteError;
use std::net::Ipv4Addr;

use bacnet_endpoint::identity::{DeviceIdentity, build_database_with_extra};
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::object_profile::FileTagsPersistence;
use bacnet_objects::traits::BACnetObject;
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

/// Validate the single durable device UUID (one source for transport+identity).
///
/// `required`: SC owners require a nonzero 16-byte UUID; BIP/MS/TP allow
/// `None` (zeros) for UUID-less operation.
pub(crate) fn parse_device_uuid(
    value: Option<Vec<u8>>,
    required: bool,
    field: &str,
) -> PyResult<[u8; 16]> {
    match value {
        None => {
            if required {
                return Err(PyValueError::new_err(format!("{field} is required")));
            }
            Ok([0; 16])
        }
        Some(bytes) => {
            let uuid: [u8; 16] = bytes
                .try_into()
                .map_err(|_| PyValueError::new_err(format!("{field} must be exactly 16 bytes")))?;
            if required && uuid == [0; 16] {
                return Err(PyValueError::new_err(format!(
                    "{field} must not be all zero"
                )));
            }
            Ok(uuid)
        }
    }
}

/// Build the single validated DeviceIdentity (builder-time only).
///
/// All Encoding failures (instance range, receive ceiling, segmentation and
/// its segment timeout, duplicate ports) map to ValueError before any
/// bind/dial. No post-start mutation exists. The identity keeps its default
/// service list: the full server lists the services it executes in the
/// Device's Protocol_Services_Supported whatever the identity says (#2617).
/// `protocol_revision` is the constructor's keyword: off the ladder, or 24
/// on a BACnet/SC link (`secure_connect`), it is a ValueError too (#2846).
pub(crate) fn build_identity(
    device_instance: u32,
    device_name: &str,
    vendor_id: u16,
    max_apdu: u16,
    segmentation: Segmentation,
    apdu_segment_timeout_ms: u64,
    device_uuid: [u8; 16],
    (protocol_revision, secure_connect): (i128, bool),
) -> PyResult<DeviceIdentity> {
    let identity = DeviceIdentity::new(device_instance, vendor_id)
        .map_err(|e| PyValueError::new_err(e.to_string()))?
        .with_protocol_revision(crate::protocol_revision::parse(
            protocol_revision,
            secure_connect,
        )?);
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

/// Attach one Network-Port entry for BIP (ValueError on duplicates/range).
pub(crate) fn with_bip_port(
    identity: DeviceIdentity,
    instance: u32,
    network_number: u32,
    ip: Ipv4Addr,
    port: u16,
) -> PyResult<DeviceIdentity> {
    identity
        .with_bip_port(instance, network_number, ip, port)
        .map_err(|e| PyValueError::new_err(e.to_string()))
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

/// Build the database from the single identity plus pending objects.
///
/// Truth direction stays identity-first: Device Object_List is seeded with
/// Device + ports + extras upfront. Duplicate names map to ValueError (server
/// parity: `ObjectDatabase::add` reports `Error::protocol(PROPERTY,
/// DUPLICATE_NAME)`, never an Encoding string). So does an object whose
/// identifier the Device, a port or another object already has (OBJECT /
/// OBJECT_IDENTIFIER_ALREADY_EXISTS, #2250). With `device_storage`, the
/// Device keeps what peers write to it in that file (#2730); a file that
/// can't be read or loaded raises, naming the path.
pub(crate) fn build_database(
    identity: &DeviceIdentity,
    extra: Vec<Box<dyn BACnetObject>>,
    device_storage: Option<&FileTagsPersistence>,
) -> PyResult<ObjectDatabase> {
    let built = match device_storage {
        Some(storage) => bacnet_objects::device_identity::build_database_with_tags_persistence(
            identity,
            std::sync::Arc::new(storage.clone()),
            extra,
        ),
        None => build_database_with_extra(identity, extra),
    };
    built.map_err(|e| match &e {
        bacnet_types::error::Error::Remote(RemoteError::Error { class, code })
            if *class == ErrorClass::PROPERTY && *code == ErrorCode::DUPLICATE_NAME =>
        {
            PyValueError::new_err(format!("duplicate object name: {e}"))
        }
        bacnet_types::error::Error::Remote(RemoteError::Error { class, code })
            if *class == ErrorClass::OBJECT
                && *code == ErrorCode::OBJECT_IDENTIFIER_ALREADY_EXISTS =>
        {
            PyValueError::new_err(format!("duplicate object identifier: {e}"))
        }
        _ => to_py_err(e),
    })
}

/// What a call that needs the running session raises before start and
/// after close (#2819): `BacnetStateError`, `state` `"not_running"`, since
/// an endpoint starts again after its close.
pub(crate) fn not_running(message: &str) -> PyErr {
    crate::errors::lifecycle_error(bacnet_types::error::Lifecycle::NotRunning, message)
}

/// What an owner's start or close failed with, `owner` being "node" or
/// "endpoint": a second start (`BacnetStateError`), a start that a close
/// cancelled, the start's or stop's own error, or a worker that ended
/// (`RuntimeError`).
pub(crate) fn owner_error(owner: &str, error: super::lifecycle::LifecycleError<PyErr>) -> PyErr {
    use super::lifecycle::LifecycleError;
    match error {
        // A lifecycle refusal: BacnetStateError, `state` already_started
        // (#1833).
        LifecycleError::AlreadyStarted => crate::errors::lifecycle_error(
            bacnet_types::error::Lifecycle::AlreadyStarted,
            format!("{owner} already started"),
        ),
        LifecycleError::StartupCancelled => {
            pyo3::exceptions::PyRuntimeError::new_err(format!("{owner} startup cancelled by close"))
        }
        LifecycleError::Operation(error) => error,
        LifecycleError::WorkerEnded => pyo3::exceptions::PyRuntimeError::new_err(format!(
            "{owner} lifecycle worker ended unexpectedly"
        )),
    }
}

#[cfg(test)]
mod build_database_tests {
    use super::*;
    use bacnet_objects::analog::AnalogInputObject;
    use bacnet_types::enums::EngineeringUnits;
    use pyo3::prelude::*;

    fn point(instance: u32, name: &str) -> Box<dyn BACnetObject> {
        Box::new(AnalogInputObject::new(instance, name, EngineeringUnits::NO_UNITS).unwrap())
    }

    /// Both duplicate kinds surface as ValueError, named for what clashed:
    /// each from its typed protocol error, the only form they take (#1833).
    #[test]
    fn duplicate_names_and_identifiers_are_value_errors() {
        Python::initialize();
        let identity = DeviceIdentity::new(1001, 42).unwrap();
        for (extra, expected) in [
            (
                vec![point(1, "same"), point(2, "same")],
                "duplicate object name",
            ),
            (
                vec![point(9, "ai-9-a"), point(9, "ai-9-b")],
                "duplicate object identifier",
            ),
        ] {
            let Err(error) = build_database(&identity, extra, None) else {
                panic!("{expected}: the database must be refused");
            };
            Python::attach(|py| {
                assert!(error.is_instance_of::<PyValueError>(py), "{expected}");
                assert!(error.to_string().contains(expected), "{error}");
            });
        }
    }

    /// A second start is a lifecycle refusal: `BacnetStateError` with
    /// `state` "already_started" and the text alone (#1833).
    #[test]
    fn a_second_start_raises_the_state_error() {
        Python::initialize();
        let error = owner_error(
            "endpoint",
            super::super::lifecycle::LifecycleError::<PyErr>::AlreadyStarted,
        );
        Python::attach(|py| {
            let class = crate::errors::state_error_type(py).unwrap().bind(py);
            let value = error.value(py);
            assert!(value.get_type().is(class));
            assert_eq!(
                value.str().unwrap().to_str().unwrap(),
                "endpoint already started"
            );
            let state: String = value.getattr("state").unwrap().extract().unwrap();
            assert_eq!(state, "already_started");
        });
    }
}
