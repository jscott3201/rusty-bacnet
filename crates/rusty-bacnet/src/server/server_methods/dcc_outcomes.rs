use super::super::*;

#[pymethods]
impl BACnetServer {
    /// Independently sample six saturating lifetime DCC completion totals.
    /// Local telemetry, not a trace bridge or durable audit log. Raises
    /// RuntimeError("server not started") before start and after stop.
    fn dcc_outcome_counters<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        crate::py_async::future_into_py(py, async move {
            let counters = {
                let guard = inner.read().await;
                guard.server()?.dcc_outcome_counters()
            };
            Ok(std::collections::HashMap::from([
                ("accepted_total", counters.accepted_total),
                ("policy_denied_total", counters.policy_denied_total),
                ("password_failure_total", counters.password_failure_total),
                ("deprecated_denied_total", counters.deprecated_denied_total),
                ("malformed_total", counters.malformed_total),
                ("throttled_total", counters.throttled_total),
            ]))
        })
    }

    /// Independently sample the two saturating lifetime ReinitializeDevice
    /// password refusal totals (#2915). Raises RuntimeError("server not
    /// started") before start and after stop.
    fn reinit_outcome_counters<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        crate::py_async::future_into_py(py, async move {
            let counters = {
                let guard = inner.read().await;
                guard.server()?.reinit_outcome_counters()
            };
            Ok(std::collections::HashMap::from([
                ("password_failure_total", counters.password_failure_total),
                ("throttled_total", counters.throttled_total),
            ]))
        })
    }
}
