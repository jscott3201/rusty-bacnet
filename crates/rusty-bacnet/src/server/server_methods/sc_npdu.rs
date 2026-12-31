use bacnet_transport::any::AnyTransport;

use super::super::*;
use crate::app_transport::AppTransport;

#[pymethods]
impl BACnetServer {
    /// Copy this started SC transport's lifetime NPDU drop counters.
    /// Requires a started SC server, even when its Hub is disconnected.
    fn sc_npdu_drop_counts<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        crate::py_async::future_into_py(py, async move {
            let counts = {
                let guard = inner.read().await;
                let server = guard.server()?;
                match server.transport().and_then(AppTransport::link) {
                    Some(AnyTransport::Sc(transport)) => transport.npdu_drop_counts(),
                    _ => {
                        return Err(PyRuntimeError::new_err(
                            "sc_npdu_drop_counts requires an SC server",
                        ));
                    }
                }
            };
            Ok(crate::sc_npdu::snapshot(counts))
        })
    }

    /// Observe the accepted active SC Hub without network I/O, as
    /// `BACnetClient.sc_peer_info()` does (#2889). Returns None while
    /// disconnected; raises RuntimeError for a stopped or non-SC server.
    /// The frozen result is historical and does not keep the server alive.
    fn sc_peer_info<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.inner.clone();
        crate::py_async::future_into_py(py, async move {
            let info = {
                let guard = inner.read().await;
                let server = guard.server()?;
                match server.transport().and_then(AppTransport::link) {
                    Some(AnyTransport::Sc(transport)) => transport.hub_peer_info().await,
                    _ => {
                        return Err(PyRuntimeError::new_err(
                            "sc_peer_info requires an SC server",
                        ));
                    }
                }
            };
            // No lifecycle lease or runtime object crosses the Python return.
            Ok(info.map(crate::sc_peer::PyScPeerInfo))
        })
    }
}
