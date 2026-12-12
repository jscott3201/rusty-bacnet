use super::super::*;
use bacnet_objects::network_port::{Bip6PortConfig, BipPortConfig, NetworkPortObject};

#[pymethods]
impl BACnetServer {
    /// Add a configured, unbound IPV4/NORMAL application Network Port snapshot.
    /// Configuration is read-only; this does not bind or inspect a socket.
    #[pyo3(signature = (instance, name, *, ip_address="0.0.0.0", udp_port=47808, network_number=0, apdu_length=1476, subnet_mask="0.0.0.0", default_gateway="0.0.0.0", dns_servers=None))]
    fn add_bip_network_port(
        &self,
        instance: u32,
        name: &str,
        ip_address: &str,
        udp_port: u16,
        network_number: u16,
        apdu_length: u32,
        subnet_mask: &str,
        default_gateway: &str,
        dns_servers: Option<Vec<String>>,
    ) -> PyResult<()> {
        let address = |text: &str| -> PyResult<[u8; 4]> {
            text.parse::<std::net::Ipv4Addr>()
                .map(|ip| ip.octets())
                .map_err(|_| pyo3::exceptions::PyValueError::new_err("expected an IPv4 address"))
        };
        let dns_servers = match dns_servers {
            Some(values) => values
                .iter()
                .map(|s| address(s))
                .collect::<PyResult<Vec<_>>>()?,
            None => vec![[0; 4]],
        };
        let config = BipPortConfig {
            network_number,
            apdu_length,
            ip_address: address(ip_address)?,
            udp_port,
            subnet_mask: address(subnet_mask)?,
            default_gateway: address(default_gateway)?,
            dns_servers,
        };
        let obj = NetworkPortObject::new_bip(instance, name, config).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a configured, unbound IPV6 (B/IPv6) application Network Port
    /// snapshot, as `add_bip_network_port` does for IPV4. Configuration is
    /// read-only; this does not bind or inspect a socket.
    #[pyo3(signature = (instance, name, *, ip_address="::", udp_port=47808, network_number=0, apdu_length=1476, prefix_length=64, default_gateway="::", dns_servers=None, multicast_address="ff05::bac0", vmac=None))]
    fn add_bip6_network_port(
        &self,
        instance: u32,
        name: &str,
        ip_address: &str,
        udp_port: u16,
        network_number: u16,
        apdu_length: u32,
        prefix_length: u8,
        default_gateway: &str,
        dns_servers: Option<Vec<String>>,
        multicast_address: &str,
        vmac: Option<Vec<u8>>,
    ) -> PyResult<()> {
        let address = |text: &str| -> PyResult<[u8; 16]> {
            text.parse::<std::net::Ipv6Addr>()
                .map(|ip| ip.octets())
                .map_err(|_| pyo3::exceptions::PyValueError::new_err("expected an IPv6 address"))
        };
        let dns_servers = match dns_servers {
            Some(values) => values
                .iter()
                .map(|s| address(s))
                .collect::<PyResult<Vec<_>>>()?,
            None => vec![[0; 16]],
        };
        let vmac = match vmac {
            Some(octets) => <[u8; 3]>::try_from(octets.as_slice())
                .map_err(|_| pyo3::exceptions::PyValueError::new_err("vmac must be 3 octets"))?,
            None => [0; 3],
        };
        let config = Bip6PortConfig {
            network_number,
            apdu_length,
            ip_address: address(ip_address)?,
            prefix_length,
            udp_port,
            default_gateway: address(default_gateway)?,
            dns_servers,
            multicast_address: address(multicast_address)?,
            vmac,
        };
        let obj = NetworkPortObject::new_bip6(instance, name, config).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add the server's BACnet/SC Network Port (#2852), for
    /// `transport="sc"`: its VMAC is `sc_vmac`, and at start it is lent the
    /// link's view, so its MAC_Address follows the VMAC the link connected
    /// with. The three certificate File keywords name the instances the
    /// port's certificate rows point at.
    ///
    /// `hub`, a running `ScHub` this device hosts, is lent to the port as
    /// its hub function: the port then serves the hub's connections and
    /// the requests it refused, read-only, and `hub_accept_uris`, the URIs
    /// nodes reach the hub by (informational, at most 16, no secrets: every
    /// reader sees them). Lending gives the port a view of the hub's
    /// records, never a way to change the hub; after the hub stops the view
    /// serves that run's records, all ended. The port dates the records by
    /// its server's clock: a hub lent to two servers dates them by the clock
    /// of the server that lent it last. Every reader of the port
    /// learns the address, VMAC and device UUID of each node the hub
    /// accepted and of each peer it refused: a site that must not show them
    /// does not lend the hub.
    #[pyo3(signature = (instance, name, *, network_number=0, apdu_length=1476, operational_certificate_file=None, issuer_certificate_files=None, certificate_signing_request_file=None, hub=None, hub_accept_uris=None))]
    fn add_sc_network_port(
        &self,
        instance: u32,
        name: &str,
        network_number: u16,
        apdu_length: u32,
        operational_certificate_file: Option<u32>,
        issuer_certificate_files: Option<(u32, u32)>,
        certificate_signing_request_file: Option<u32>,
        hub: Option<PyRef<'_, crate::hub::PyScHub>>,
        hub_accept_uris: Option<Vec<String>>,
    ) -> PyResult<()> {
        if self.transport_type != "sc" {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "add_sc_network_port requires transport=\"sc\"",
            ));
        }
        let vmac = self
            .sc_vmac
            .as_deref()
            .and_then(|octets| <[u8; 6]>::try_from(octets).ok())
            .ok_or_else(|| {
                pyo3::exceptions::PyValueError::new_err("sc_vmac must be exactly 6 bytes")
            })?;
        let mut profile = crate::sc_identity::port_profile(
            operational_certificate_file,
            issuer_certificate_files,
            certificate_signing_request_file,
        )?;
        match (hub, hub_accept_uris) {
            (Some(hub), uris) => {
                let function = bacnet_objects::network_port::ScHubFunction::new(hub.port_status()?)
                    .with_accept_uris(uris.unwrap_or_default());
                profile = profile.with_hub_function(function);
                profile
                    .check()
                    .map_err(|error| pyo3::exceptions::PyValueError::new_err(error.to_string()))?;
            }
            (None, Some(_)) => {
                return Err(pyo3::exceptions::PyValueError::new_err(
                    "hub_accept_uris needs a hub",
                ));
            }
            (None, None) => {}
        }
        let obj = NetworkPortObject::new_sc_with_profile(
            instance,
            name,
            network_number,
            vmac,
            apdu_length,
            profile,
        )
        .map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }
}
