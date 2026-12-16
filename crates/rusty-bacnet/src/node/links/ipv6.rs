//! The B/IPv6 link of `BACnetNode.ipv6(...)` (#2617).

use std::net::Ipv6Addr;

use bacnet_endpoint::link::Bip6Link;
use bacnet_transport::bip6::Bip6ForeignDeviceConfig;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use super::NodeLink;

/// A B/IPv6 link's settings.
#[derive(Clone)]
pub(crate) struct Ipv6Node {
    pub(super) interface: Ipv6Addr,
    pub(super) port: u16,
    share_wildcard_port: bool,
    foreign_device: Option<Bip6ForeignDeviceConfig>,
}

impl Ipv6Node {
    /// The link these settings describe.
    pub(super) fn link(&self) -> Bip6Link {
        let link =
            Bip6Link::new(self.interface, self.port).share_wildcard_port(self.share_wildcard_port);
        match &self.foreign_device {
            Some(foreign) => link.foreign_device(foreign.clone()),
            None => link,
        }
    }
}

/// The B/IPv6 link keywords, read as `BACnetClient(transport="ipv6")`
/// reads its own.
pub(super) fn ipv6_link(
    interface: &str,
    port: u16,
    share_wildcard_port: bool,
    foreign_device: Option<PyRef<'_, crate::bip_options::PyForeignDevice>>,
) -> PyResult<NodeLink> {
    let interface = interface
        .parse::<Ipv6Addr>()
        .map_err(|error| PyValueError::new_err(format!("invalid IPv6 interface: {error}")))?;
    let foreign_device = crate::bip_options::ip_modes("ipv6", None, foreign_device)?.bip6_foreign;
    Ok(NodeLink::Ipv6(Ipv6Node {
        interface,
        port,
        share_wildcard_port,
        foreign_device,
    }))
}
