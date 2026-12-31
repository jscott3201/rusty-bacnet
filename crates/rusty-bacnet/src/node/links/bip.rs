//! The B/IP link of the `.bip(...)` constructors (#2617, #2930).

use std::net::Ipv4Addr;

use bacnet_endpoint::link::BipLink;
use bacnet_transport::bip::{BipMode, BipMulticast, BipTransport};
use pyo3::prelude::*;

use super::NodeLink;

/// A B/IP link's settings.
#[derive(Clone)]
pub(crate) struct BipNode {
    pub(super) interface: Ipv4Addr,
    pub(super) port: u16,
    pub(super) broadcast: Ipv4Addr,
    share_port_by_address: bool,
    share_wildcard_port: bool,
    mode: BipMode,
    multicast: Option<BipMulticast>,
}

impl BipNode {
    /// Bind what the transport will bind, and let it go.
    pub(super) fn probe(&self) -> PyResult<()> {
        let mut probe = BipTransport::new(self.interface, self.port, self.broadcast);
        probe.set_share_port_by_address(self.share_port_by_address);
        probe.set_share_wildcard_port(self.share_wildcard_port);
        probe.check_bind().map_err(crate::errors::to_py_err)
    }

    /// The link these settings describe.
    pub(super) fn link(&self) -> BipLink {
        BipLink::new(self.interface, self.port, self.broadcast)
            .share_port_by_address(self.share_port_by_address)
            .share_wildcard_port(self.share_wildcard_port)
            .mode(self.mode.clone())
            .multicast(self.multicast)
    }
}

/// The B/IP link keywords, checked without I/O.
#[allow(clippy::too_many_arguments)]
pub(crate) fn bip_link(
    py: Python<'_>,
    interface: &str,
    port: u16,
    broadcast_address: &str,
    share_port_by_address: bool,
    share_wildcard_port: bool,
    bbmd: Option<PyRef<'_, crate::bip_options::PyBbmd>>,
    foreign_device: Option<PyRef<'_, crate::bip_options::PyForeignDevice>>,
    multicast: Option<PyRef<'_, crate::bip_options::PyMulticast>>,
) -> PyResult<NodeLink> {
    let mode = crate::bip_options::bip_mode("bip", bbmd, foreign_device)?;
    let interface = crate::bip_options::interface_ipv4(py, interface)?;
    let multicast = crate::bip_options::bip_multicast(
        "bip",
        interface,
        port,
        share_port_by_address,
        &mode,
        multicast,
    )?;
    let broadcast = crate::node::identity::parse_ipv4(broadcast_address, "broadcast_address")?;
    Ok(NodeLink::Bip(Box::new(BipNode {
        interface,
        port,
        broadcast,
        share_port_by_address,
        share_wildcard_port,
        mode,
        multicast,
    })))
}
