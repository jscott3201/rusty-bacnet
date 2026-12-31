//! The B/IPv6 link of the `.ipv6(...)` constructors (#2617, #2930).

use std::net::Ipv6Addr;

use bacnet_endpoint::link::Bip6Link;
use bacnet_transport::bip6::Bip6ForeignDeviceConfig;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

/// A B/IPv6 link's settings.
#[derive(Clone)]
pub(crate) struct Ipv6Node {
    pub(super) interface: Ipv6Addr,
    pub(super) port: u16,
    share_wildcard_port: bool,
    foreign_device: Option<Bip6ForeignDeviceConfig>,
}

impl Ipv6Node {
    /// Whether the link registers as a foreign device.
    pub(crate) fn is_foreign_device(&self) -> bool {
        self.foreign_device.is_some()
    }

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

/// The B/IPv6 link keywords, checked without I/O.
pub(crate) fn ipv6_link(
    _py: Python<'_>,
    interface: &str,
    port: u16,
    share_wildcard_port: bool,
    foreign_device: Option<PyRef<'_, crate::bip_options::PyForeignDevice>>,
) -> PyResult<Ipv6Node> {
    let interface = interface
        .parse::<Ipv6Addr>()
        .map_err(|error| PyValueError::new_err(format!("invalid IPv6 interface: {error}")))?;
    let foreign_device = foreign_device
        .map(|foreign| crate::bip_options::bip6_foreign(&foreign))
        .transpose()?;
    Ok(Ipv6Node {
        interface,
        port,
        share_wildcard_port,
        foreign_device,
    })
}
