//! The link of the `.router(...)` constructors: a `BACnetRouter`'s own
//! application port (#2071, #3191). The node's Device is then the router's, at the router's address
//! on each of its networks.

use bacnet_endpoint::link::Prebuilt;
use bacnet_network::router::RouterApplicationPort;
use pyo3::prelude::*;

use super::NodeLink;
use crate::router::PyBACnetRouter;
use crate::router::application::RouterApplication;

/// The router a node runs on, by its lifecycle, and its networks.
#[derive(Clone)]
pub(crate) struct RouterNode {
    application: RouterApplication,
    networks: Vec<u16>,
}

impl RouterNode {
    /// The router's networks, for `repr()`.
    pub(super) fn describe(&self) -> String {
        format!("networks={:?}", self.networks)
    }

    /// The number of the router's ports, of which there are at most 255.
    pub(super) fn ports(&self) -> u8 {
        u8::try_from(self.networks.len()).unwrap_or(u8::MAX)
    }

    /// Take the port the running router parked. A start that gets this far
    /// has spent it, however the start ends, until the router's next one.
    pub(super) async fn open(&self) -> PyResult<Prebuilt<RouterApplicationPort>> {
        self.application.take().await.map(Prebuilt::new)
    }
}

/// The reader of a router's link keywords: it has none, `router` itself
/// being the constructor's first argument.
pub(crate) fn no_keywords(_py: Python<'_>) -> PyResult<()> {
    Ok(())
}

/// The link of `stack`, "client" or "node", on `router`: refused when the
/// router has no application port.
pub(crate) fn router_link(router: &PyBACnetRouter, stack: &str) -> PyResult<NodeLink> {
    Ok(NodeLink::Router(Box::new(RouterNode {
        application: router.application_for(stack)?,
        networks: router.networks(),
    })))
}
