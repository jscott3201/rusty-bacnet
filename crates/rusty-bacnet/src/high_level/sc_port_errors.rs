//! The exceptions of a BACnet/SC port's certificate steps (#2852), on
//! another device (`Device.stage_sc_certificate` and its neighbours) and on
//! the application's own port (`BACnetServer.stage_sc_certificate` and its
//! neighbours).
//!
//! Each is a `BacnetScPortError`, a `BacnetError`, and says what it can by
//! its class, so a caller never reads the message:
//!
//! - BacnetNotScPortError, BacnetNoCertificateFilesError: the object is not
//!   a BACnet/SC port with certificate Files; only the read went;
//! - BacnetOtherDeviceError, BacnetCertificateUnsendableError: nothing was
//!   sent, so the File is as it was;
//! - BacnetFileEmptiedError: the device took File_Size 0 and refused the
//!   certificate with its Error or Reject, or that never went, so the File
//!   is empty;
//! - BacnetFileMayBeEmptyError: a write ended any other way (no answer, an
//!   Abort, a failure before it went), so whether the device carried it
//!   out is not known; `emptied` says whether File_Size 0 was confirmed;
//! - BacnetVerdictUnreadError: the device took VALIDATE_CHANGES and the
//!   verdict's read failed;
//! - BacnetScPortRefusedError: the application's own call refused for the
//!   port's state, `reason` naming it.
//!
//! A step that failed after a request went keeps that request's exception
//! as `__cause__`. None of them is a BacnetTimeoutError, even when the
//! cause is: a retry on timeouts leaves a stage that may have emptied a
//! File alone.

use bacnet_ops::OpsError;
use bacnet_ops::label::kebab;
use bacnet_ops::sc_port::ScPortFault;
use bacnet_ops::target::AddressStyle;
use pyo3::create_exception;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use super::ops_err;
use crate::errors::BacnetError;
use crate::types::{PyObjectIdentifier, PyPropertyIdentifier};

create_exception!(rusty_bacnet, BacnetScPortError, BacnetError);
create_exception!(rusty_bacnet, BacnetNotScPortError, BacnetScPortError);
create_exception!(
    rusty_bacnet,
    BacnetNoCertificateFilesError,
    BacnetScPortError
);
create_exception!(rusty_bacnet, BacnetOtherDeviceError, BacnetScPortError);
create_exception!(
    rusty_bacnet,
    BacnetCertificateUnsendableError,
    BacnetScPortError
);
create_exception!(rusty_bacnet, BacnetFileEmptiedError, BacnetScPortError);
create_exception!(rusty_bacnet, BacnetFileMayBeEmptyError, BacnetScPortError);
create_exception!(rusty_bacnet, BacnetVerdictUnreadError, BacnetScPortError);
create_exception!(rusty_bacnet, BacnetScPortRefusedError, BacnetScPortError);

/// `fault` as the exception a `Device` call raises, a device's address in
/// `style`, the client's link's. A step that failed after a request went
/// has that request's exception as `__cause__`.
pub(super) fn fault_err(fault: ScPortFault, style: AddressStyle) -> PyErr {
    let message = fault.to_string();
    // A file's slot and the File, for the three stage faults that name them.
    let slot_file = |error: &PyErr, slot: bacnet_ops::sc_port::CertificateSlot, file| {
        set(error, "slot", slot.name());
        set(error, "file", PyObjectIdentifier::from_rust(file));
    };
    match fault {
        ScPortFault::NotScPort { port, network_type } => {
            let error = BacnetNotScPortError::new_err(message);
            set(&error, "port", PyObjectIdentifier::from_rust(port));
            set(&error, "network_type", network_type.map(kebab));
            error
        }
        ScPortFault::NoCertificateFiles { port, property } => {
            let error = BacnetNoCertificateFilesError::new_err(message);
            set(&error, "port", PyObjectIdentifier::from_rust(port));
            set(
                &error,
                "property_id",
                PyPropertyIdentifier { inner: property },
            );
            error
        }
        // A certificate the slot doesn't take: the call refuses it before
        // the Future is made, as it refuses a bad argument; this is the
        // same refusal, should the step itself find it.
        ScPortFault::NotACertificate { .. } => PyValueError::new_err(message),
        ScPortFault::OtherDevice { read_at, sends_to } => {
            // The addresses in the link's own form, as `address` gives them.
            let (read_at, sends_to) = (read_at.styled(style), sends_to.styled(style));
            let error = BacnetOtherDeviceError::new_err(format!(
                "not sent: the port was read at {read_at}, but the device is now at \
                 {sends_to}; read the port again"
            ));
            set(&error, "read_at", read_at);
            set(&error, "sends_to", sends_to);
            error
        }
        ScPortFault::Unsendable { slot, file, source } => {
            let error = BacnetCertificateUnsendableError::new_err(message);
            slot_file(&error, slot, file);
            caused(error, *source, style)
        }
        ScPortFault::Emptied { slot, file, source } => {
            let error = BacnetFileEmptiedError::new_err(message);
            slot_file(&error, slot, file);
            caused(error, *source, style)
        }
        ScPortFault::MayBeEmpty {
            slot,
            file,
            emptied,
            source,
        } => {
            let error = BacnetFileMayBeEmptyError::new_err(message);
            slot_file(&error, slot, file);
            set(&error, "emptied", emptied);
            caused(error, *source, style)
        }
        ScPortFault::VerdictUnread { port, source } => {
            let error = BacnetVerdictUnreadError::new_err(message);
            set(&error, "port", PyObjectIdentifier::from_rust(port));
            caused(error, *source, style)
        }
        // `ScPortFault` is non-exhaustive: a fault added after this was
        // written is still a BacnetScPortError, with its text.
        _ => BacnetScPortError::new_err(message),
    }
}

/// BacnetScPortRefusedError for the application's call on its own port
/// `instance`, refused for `reason` (`"activation_off"`,
/// `"takes_no_changes"`, `"hub_lent"` or `"nothing_waits"`).
pub(crate) fn port_refused(message: String, instance: u32, reason: &'static str) -> PyErr {
    let error = BacnetScPortRefusedError::new_err(message);
    set(&error, "instance", instance);
    set(&error, "reason", reason);
    error
}

/// `error` with `source`'s exception as its `__cause__`.
fn caused(error: PyErr, source: OpsError, style: AddressStyle) -> PyErr {
    let cause = ops_err(source, style);
    let _ = crate::py_async::attach(|py| {
        error.set_cause(py, Some(cause));
        Ok(())
    });
    error
}

/// Set `name` on `error`. Futures call this on binding threads, so it goes
/// through the exit gate; a finalizing interpreter keeps the message alone.
fn set<V>(error: &PyErr, name: &str, value: V)
where
    V: for<'py> IntoPyObject<'py>,
{
    let _ = crate::py_async::attach(|py| {
        let _ = error.value(py).setattr(name, value);
        Ok(())
    });
}

/// The attributes each class carries, None on the class.
const ATTRIBUTES: [(&str, &[&str]); 8] = [
    ("BacnetNotScPortError", &["port", "network_type"]),
    ("BacnetNoCertificateFilesError", &["port", "property_id"]),
    ("BacnetOtherDeviceError", &["read_at", "sends_to"]),
    ("BacnetCertificateUnsendableError", &["slot", "file"]),
    ("BacnetFileEmptiedError", &["slot", "file"]),
    ("BacnetFileMayBeEmptyError", &["slot", "file", "emptied"]),
    ("BacnetVerdictUnreadError", &["port"]),
    ("BacnetScPortRefusedError", &["instance", "reason"]),
];

/// Register the exception types, their attributes None on the class.
pub(super) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    m.add("BacnetScPortError", py.get_type::<BacnetScPortError>())?;
    let types = [
        py.get_type::<BacnetNotScPortError>(),
        py.get_type::<BacnetNoCertificateFilesError>(),
        py.get_type::<BacnetOtherDeviceError>(),
        py.get_type::<BacnetCertificateUnsendableError>(),
        py.get_type::<BacnetFileEmptiedError>(),
        py.get_type::<BacnetFileMayBeEmptyError>(),
        py.get_type::<BacnetVerdictUnreadError>(),
        py.get_type::<BacnetScPortRefusedError>(),
    ];
    for (class, (name, attributes)) in types.into_iter().zip(ATTRIBUTES) {
        for attribute in attributes {
            class.setattr(*attribute, py.None())?;
        }
        m.add(name, class)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "sc_port_errors_tests.rs"]
mod tests;
