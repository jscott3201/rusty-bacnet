use super::super::*;
use bacnet_server::sc_port_change::ScPortActivation;
use pyo3::types::PyDict;

#[pymethods]
impl BACnetServer {
    /// Whether the server puts changes to its BACnet/SC Network Port into
    /// effect, as its start decided, and when it doesn't, why (#2852); and
    /// how many saves that were to put the storage back after a refused
    /// activation failed. Raises RuntimeError("server not started") before
    /// start and after stop.
    fn sc_port_activation<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        crate::py_async::future_into_py(py, async move {
            let (activation, rollback_failures) = {
                let guard = inner.read().await;
                let server = guard.server()?;
                let counters = server.sc_port_decision_counters();
                (
                    server.sc_port_activation(),
                    counters.storage_rollback_failures,
                )
            };
            activation_dict(&activation, rollback_failures)
        })
    }
}

/// `activation`, and the count of roll-back saves that failed, as the dict
/// `sc_port_activation()` returns.
fn activation_dict(activation: &ScPortActivation, rollback_failures: u64) -> PyResult<Py<PyAny>> {
    let refused = match activation {
        ScPortActivation::StorageRefused { port, error } => {
            Some((port.instance_number(), error.as_str()))
        }
        _ => None,
    };
    crate::py_async::attach(|py| {
        let dict = PyDict::new(py);
        dict.set_item("activates", activation.activates())?;
        dict.set_item("state", activation_state(activation))?;
        dict.set_item("port", refused.map(|(port, _)| port))?;
        dict.set_item("error", refused.map(|(_, error)| error))?;
        dict.set_item("storage_rollback_failures", rollback_failures)?;
        Ok(dict.into_any().unbind())
    })
}

/// `activation`'s `state`, as `sc_port_activation()` names it.
pub(super) fn activation_state(activation: &ScPortActivation) -> &'static str {
    match activation {
        ScPortActivation::Activates => "activates",
        ScPortActivation::NotConfigured => "not_configured",
        ScPortActivation::NoPortTakesChanges => "no_port_takes_changes",
        ScPortActivation::StorageRefused { .. } => "storage_refused",
        // A later reason has no name here yet: it isn't "activates".
        _ => "other",
    }
}
