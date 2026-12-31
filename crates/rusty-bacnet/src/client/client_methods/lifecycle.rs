use super::super::*;

#[pymethods]
impl BACnetClient {
    /// Start the client (called by `async with`). A node's client
    /// (`node.client`) raises RuntimeError: its node starts and stops it
    /// (#2617).
    fn __aenter__<'py>(slf: Bound<'py, Self>, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        crate::logging_bridge::refresh_at_start(py);
        let self_ref = slf.clone().unbind();
        let this = slf.borrow();
        let inner = this.inner.clone();
        // Only a node's client has no link of its own.
        let Some(link) = this.link.clone() else {
            return Err(node_refusal("async with"));
        };
        let device_instance = this.device_instance;
        let (timeout_ms, interval_ms) = (this.apdu_timeout_ms, this.min_request_interval_ms);
        let accept_complex_ack = this.accept_complex_ack_for_simple_services;
        let (write_policy, resolve_scope) = (this.write_policy, this.resolve_scope);
        let watch_settings = this.watch_settings.clone();
        drop(this);

        crate::py_async::future_into_py(py, async move {
            let mut slot = state::starting(&inner).await?;
            // On a router this takes its application port, which is spent
            // from here on. Nothing the build checks before starting the
            // port can fail: the constructor checked the request settings,
            // the rest are defaults, and every router port carries a full
            // APDU. So a taken port is a started one.
            let (transport, sc_events) = Box::pin(link.open(device_instance, None))
                .await?
                .transport(device_instance)?;
            let core = Box::pin(
                client::BACnetClient::generic_builder()
                    .transport(transport)
                    .apdu_timeout_ms(timeout_ms)
                    .min_request_interval_ms(interval_ms)
                    .accept_complex_ack_for_simple_services(accept_complex_ack)
                    .build(),
            )
            .await
            .map_err(to_py_err)?;
            // Subscribed before the client started, so the first
            // connection_events() sees the first Connected (#1908).
            if let Some(events) = sc_events {
                inner.keep_first_sc_events(events);
            }
            *slot = Some(
                state::Started::new(core, write_policy, resolve_scope).with_watches(watch_settings),
            );
            Ok(self_ref)
        })
    }

    /// Stop the client (called by `async with` exit).
    #[pyo3(signature = (_exc_type=None, _exc_val=None, _exc_tb=None))]
    fn __aexit__<'py>(
        &self,
        py: Python<'py>,
        _exc_type: Option<Bound<'py, PyAny>>,
        _exc_val: Option<Bound<'py, PyAny>>,
        _exc_tb: Option<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.stop(py)
    }
    /// Stop admission, drain outstanding operations, and join native teardown.
    ///
    /// Cancelling this Future leaves shutdown running. A later stop joins that
    /// same task. Draining depends on request completion or cancellation.
    /// A node's client (`node.client`) raises RuntimeError: its node's close
    /// stops it (#2617).
    fn stop<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        if self.inner.owner() == state::Owner::Node {
            return Err(node_refusal("stop()"));
        }
        crate::py_async::future_into_py(py, crate::unit_result(state::close(self.inner.clone())))
    }
}

/// What a node's client refuses (`call`, its `async with` or `stop()`):
/// its node starts and stops it (#2617).
fn node_refusal(call: &str) -> PyErr {
    PyRuntimeError::new_err(format!(
        "{call} refused: this BACnetClient is a node's, which starts it with the node's \
         start() and stops it with the node's close()"
    ))
}
