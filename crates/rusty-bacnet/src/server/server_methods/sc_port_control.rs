//! The application's own changes to its BACnet/SC port (#2852), as the
//! Rust server's `BACnetServer::sc_port` makes them: stage a certificate or
//! a direct-connect setting, have the port's link judge what waits, and put
//! it in force. No `sc_port_change_policy` is asked, since the application
//! owns the device; each call is logged and audited from the local device,
//! as a peer's request is. A node's server (`node.server`) has them too.

use super::super::*;
use bacnet_ops::sc_port::CertificateSlot;
use bacnet_server::sc_port_change::{ScPortApiError, ScPortStage};
use bacnet_types::error::Lifecycle;
use pyo3::exceptions::PyValueError;

use crate::high_level::{BacnetScPortError, PyScPortVerdict, sc_port_refused};

#[pymethods]
impl BACnetServer {
    /// Stage `pem` in `slot` (`"operational"`, `"issuer-1"` or
    /// `"issuer-2"`) of the server's BACnet/SC port `port`, an instance:
    /// it replaces what the slot's File holds, as File_Size 0 and then the
    /// certificate would, and waits, Changes_Pending reading TRUE, until
    /// `activate_sc_port` or a peer's ReinitializeDevice puts it in force.
    /// `pem` is one PEM certificate as bytes or str; an empty one empties
    /// the slot.
    ///
    /// A wrong type raises TypeError and a slot name ValueError, before the
    /// Future is made. On await: ValueError for an instance with no
    /// BACnet/SC port; BacnetScPortRefusedError when the port takes no
    /// change (`reason`: `"activation_off"`, `"takes_no_changes"` or
    /// `"hub_lent"`); BacnetProtocolError for octets the TLS library does
    /// not read as one certificate (SECURITY / CERTIFICATE_MALFORMED) or
    /// too long for the File (OBJECT / FILE_FULL); BacnetStateError before
    /// start, after stop, or while the server stops.
    #[pyo3(signature = (port, slot, pem))]
    fn stage_sc_certificate<'py>(
        &self,
        py: Python<'py>,
        port: u32,
        slot: &Bound<'py, PyAny>,
        pem: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let slot = crate::high_level::slot_arg(slot)?;
        let pem = crate::high_level::pem_arg(pem)?;
        let change = match slot {
            CertificateSlot::Operational => ScPortStage::OperationalCertificate(pem),
            CertificateSlot::FirstIssuer => ScPortStage::IssuerCertificate { slot: 1, pem },
            CertificateSlot::SecondIssuer => ScPortStage::IssuerCertificate { slot: 2, pem },
        };
        let staged = stage(self.inner.clone(), port, change);
        crate::py_async::future_into_py(py, crate::unit_result(staged))
    }

    /// Stage one of the BACnet/SC port `port`'s direct-connect settings:
    /// `initiate` (SC_Direct_Connect_Initiate_Enable) or `accept`
    /// (SC_Direct_Connect_Accept_Enable), one per call. It waits as a
    /// staged certificate does. Neither or both raise ValueError before the
    /// Future is made; a setting the link was not built for raises
    /// BacnetProtocolError (PROPERTY / WRITE_ACCESS_DENIED) on await, and
    /// the rest as `stage_sc_certificate`.
    #[pyo3(signature = (port, *, initiate=None, accept=None))]
    fn stage_sc_direct_connect<'py>(
        &self,
        py: Python<'py>,
        port: u32,
        initiate: Option<bool>,
        accept: Option<bool>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let change = match (initiate, accept) {
            (Some(on), None) => ScPortStage::DirectInitiate(on),
            (None, Some(on)) => ScPortStage::DirectAccept(on),
            _ => {
                return Err(PyValueError::new_err(
                    "give one of initiate= and accept=: each setting is staged by its own call",
                ));
            }
        };
        let staged = stage(self.inner.clone(), port, change);
        crate::py_async::future_into_py(py, crate::unit_result(staged))
    }

    /// Have the BACnet/SC port `port`'s link judge what waits, changing
    /// nothing, as a peer's VALIDATE_CHANGES does, and return its verdict,
    /// an `ScPortVerdict`, which the port's Command_Validation_Result then
    /// reads. A write that lands after the copy the link judged makes it
    /// OBJECT / BUSY. On await, the refusals of `stage_sc_certificate`.
    fn validate_sc_port<'py>(&self, py: Python<'py>, port: u32) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        crate::py_async::future_into_py(py, async move {
            let health = {
                let guard = inner.read().await;
                guard.server()?.sc_port(port).validate().await
            };
            let health = health.map_err(|error| api_err(error, port))?;
            PyScPortVerdict::of_health(&health).map_err(to_py_err)
        })
    }

    /// Put what waits on the BACnet/SC port `port` in force, as a peer's
    /// ReinitializeDevice ACTIVATE_CHANGES would, without its password, its
    /// policy and `on_reinitialize`: the link prepares what waits, storage
    /// keeps it, and the link then connects again under it. A refusal
    /// leaves the changes waiting and the connections as they were, and
    /// puts storage back to what runs with one more save. When that save
    /// fails, storage keeps the refused set, which the next start would
    /// run: it is logged at warn and counted in `sc_port_activation()`'s
    /// `storage_rollback_failures`.
    ///
    /// On await: BacnetScPortRefusedError with `reason` `"nothing_waits"`
    /// when nothing waits on the port; BacnetProtocolError for a set the
    /// link refuses (PROPERTY / INVALID_CONFIGURATION_DATA), a change that
    /// moved on since it was prepared, or storage's failure; and the other
    /// refusals of `stage_sc_certificate`.
    fn activate_sc_port<'py>(&self, py: Python<'py>, port: u32) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        crate::py_async::future_into_py(
            py,
            crate::unit_result(async move {
                let activated = {
                    let guard = inner.read().await;
                    guard.server()?.sc_port(port).activate().await
                };
                activated.map_err(|error| api_err(error, port))
            }),
        )
    }
}

/// Stage `change` on the server's BACnet/SC port `port`.
async fn stage(inner: ServerHost, port: u32, change: ScPortStage) -> PyResult<()> {
    let staged = {
        let guard = inner.read().await;
        guard.server()?.sc_port(port).stage(change).await
    };
    staged.map_err(|error| api_err(error, port))
}

/// `error`, the application's call on its port `instance` refused, as the
/// Python exception it raises.
fn api_err(error: ScPortApiError, instance: u32) -> PyErr {
    let message = error.to_string();
    match error {
        ScPortApiError::Stopped => crate::errors::lifecycle_error(Lifecycle::Stopping, message),
        ScPortApiError::UnknownPort { .. } => PyValueError::new_err(message),
        ScPortApiError::ActivationOff(activation) => sc_port_refused(
            format!(
                "BACnet/SC port changes can't be activated on this server: its start decided \
                 '{}' (see sc_port_activation())",
                super::sc_port_activation::activation_state(&activation)
            ),
            instance,
            "activation_off",
        ),
        ScPortApiError::TakesNoChanges { instance } => {
            sc_port_refused(message, instance, "takes_no_changes")
        }
        ScPortApiError::HubLent { instance } => sc_port_refused(message, instance, "hub_lent"),
        ScPortApiError::NothingWaits { instance } => {
            sc_port_refused(message, instance, "nothing_waits")
        }
        ScPortApiError::Refused(error) => to_py_err(error),
        // Non-exhaustive: a refusal added after this was written.
        _ => BacnetScPortError::new_err(message),
    }
}
