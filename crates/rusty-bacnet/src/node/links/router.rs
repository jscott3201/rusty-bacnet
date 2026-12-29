//! `BACnetNode.router(...)`'s link: a `BACnetRouter`'s own application port
//! (#3191). The node's Device is then the router's, at the router's address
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

    /// Take the port the running router parked. A start that gets this far
    /// has spent it, however the start ends, until the router's next one.
    pub(super) async fn open(&self) -> PyResult<Prebuilt<RouterApplicationPort>> {
        self.application.take().await.map(Prebuilt::new)
    }
}

/// The link `router` names, refused when the router has no application
/// port.
pub(super) fn router_link(router: &PyBACnetRouter) -> PyResult<NodeLink> {
    Ok(NodeLink::Router(Box::new(RouterNode {
        application: router.application_for("node")?,
        networks: router.networks(),
    })))
}
