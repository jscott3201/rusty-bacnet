//! `BACnetNode`'s constructors, one per link (#2617, design note §8.1):
//! `BACnetNode.bip(...)`, `.ipv6(...)`, `.sc(...)`, `.mstp(...)` and
//! `.router(...)`, on a `BACnetRouter`'s own application port. Each takes
//! its link's keywords, unprefixed, and the keyword groups every link
//! shares (§8.2): the Device's, `BACnetServer`'s server keywords and
//! `BACnetClient`'s high-level ones. One macro writes the shared groups
//! into each constructor ([`constructors`]), so they keep one list of names
//! and defaults. Each link's settings and their reader have a file here, and
//! its keywords are listed in [`link_keywords`], which `BACnetClient`'s and
//! `BACnetServer`'s constructors use too (#2930).

use std::net::{IpAddr, Ipv4Addr};

use bacnet_endpoint::identity::DeviceIdentity;
use bacnet_endpoint::link::{Bip6Link, BipLink, LinkNode, MstpLink, Prebuilt};
use bacnet_network::router::RouterApplicationPort;
use bacnet_transport::bip::BipTransport;
use bacnet_transport::bip6::{Bip6Transport, Bip6Vmac};
use bacnet_transport::port::TransportPort;
use bacnet_transport::sc::{ScEvent, ScTransport};
use bacnet_transport::sc_tls::TlsWebSocket;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use tokio::sync::broadcast;

use super::class::{NodeConfig, Served, open};
use super::running::{Running, Session};
use super::source_audit::AuditLink;
use crate::app_transport::AppTransport;
use crate::client::ClientInner;

mod bip;
mod constructors;
mod ipv6;
pub(crate) mod link_keywords;
pub(crate) mod mstp;
#[cfg(test)]
mod mstp_options_tests;
#[cfg(test)]
mod mstp_tests;
mod router;
pub(crate) mod sc;
#[cfg(test)]
pub(crate) mod test_serial;

pub(crate) use bip::bip_link;
pub(crate) use ipv6::{Ipv6Node, ipv6_link};
pub(crate) use mstp::mstp_link;
pub(crate) use router::{no_keywords, router_link};
pub(crate) use sc::{sc_link, sc_only_link};

/// The largest APDU any link carries, which a node accepts unless told.
const MAX_APDU: u16 = 1476;

/// The link of a node, or of a client or server of its own (#2930),
/// validated at construction.
#[derive(Clone)]
pub(crate) enum NodeLink {
    // Boxed, all but the small one: a B/IP link's mode holds its BBMD
    // settings, and the others' hold paths and policies.
    Bip(Box<bip::BipNode>),
    Ipv6(ipv6::Ipv6Node),
    Sc(Box<sc::ScNode>),
    Mstp(Box<mstp::MstpLinkSettings>),
    Router(Box<router::RouterNode>),
}

/// A link opened for one start, before the start puts any object in the
/// node's database: a BACnet/SC hub dialed, an MS/TP serial port open, a
/// router's application port taken. The IP links bind when the node starts.
pub(crate) enum OpenedLink {
    Bip(BipLink),
    Ipv6(Bip6Link),
    Sc(Box<Prebuilt<ScTransport<TlsWebSocket>>>),
    Mstp(MstpLink<mstp::LinkSerial>),
    Router(Box<Prebuilt<RouterApplicationPort>>),
}

impl NodeLink {
    /// The link's name, as `status()` gives it and as its constructor is
    /// called.
    pub(crate) fn transport(&self) -> &'static str {
        match self {
            Self::Bip(_) => "bip",
            Self::Ipv6(_) => "ipv6",
            Self::Sc(_) => "sc",
            Self::Mstp(_) => "mstp",
            Self::Router(_) => "router",
        }
    }

    /// The link's address settings, for `repr()`.
    pub(crate) fn describe(&self) -> String {
        match self {
            Self::Bip(link) => format!("{}:{}", link.interface, link.port),
            Self::Ipv6(link) => format!("[{}]:{}", link.interface, link.port),
            Self::Sc(link) => format!("vmac={}", vmac_text(&link.settings.vmac())),
            Self::Mstp(link) => format!("station={}", link.station()),
            Self::Router(link) => link.describe(),
        }
    }

    /// The B/IP broadcast address a recipient is checked against, `None`
    /// on other links.
    pub(crate) fn bip_broadcast(&self) -> Option<Ipv4Addr> {
        match self {
            Self::Bip(link) => Some(link.broadcast),
            Self::Ipv6(_) | Self::Sc(_) | Self::Mstp(_) | Self::Router(_) => None,
        }
    }

    /// The interface and UDP port of an IP link, `None` on other links.
    pub(crate) fn ip_socket(&self) -> Option<(IpAddr, u16)> {
        match self {
            Self::Bip(link) => Some((link.interface.into(), link.port)),
            Self::Ipv6(link) => Some((link.interface.into(), link.port)),
            Self::Sc(_) | Self::Mstp(_) | Self::Router(_) => None,
        }
    }

    /// The VMAC a BACnet/SC Network Port of the node's has, `None` on other
    /// links.
    pub(crate) fn sc_vmac(&self) -> Option<[u8; 6]> {
        match self {
            Self::Sc(link) => Some(link.settings.vmac()),
            Self::Bip(_) | Self::Ipv6(_) | Self::Mstp(_) | Self::Router(_) => None,
        }
    }

    /// The device UUID of a link that has one of its own: a BACnet/SC link
    /// and its Device share one.
    pub(crate) fn device_uuid(&self) -> Option<[u8; 16]> {
        match self {
            Self::Sc(link) => Some(link.settings.device_uuid()),
            Self::Bip(_) | Self::Ipv6(_) | Self::Mstp(_) | Self::Router(_) => None,
        }
    }

    /// The link keywords that describe the node's Device, and whether each
    /// was given: a silent node refuses them.
    pub(super) fn device_keywords(&self) -> &[(&'static str, bool)] {
        match self {
            Self::Sc(link) => &link.certificate_files,
            Self::Bip(_) | Self::Ipv6(_) | Self::Mstp(_) | Self::Router(_) => &[],
        }
    }

    /// The keywords that configure the server's BACnet/SC port (#2852),
    /// which a silent node refuses and a server takes with its own; `None`
    /// on a link with no such port, which takes neither.
    pub(super) fn sc_port_keywords(&self) -> Option<&crate::sc_port::ScPortKeywords> {
        match self {
            Self::Sc(link) => Some(&link.port),
            Self::Bip(_) | Self::Ipv6(_) | Self::Mstp(_) | Self::Router(_) => None,
        }
    }

    /// `max_apdu` as this link takes it: left out, the largest the link
    /// carries; given, refused where the link's frames can't carry it.
    pub(super) fn max_apdu(&self, given: Option<u16>) -> PyResult<u16> {
        match self {
            Self::Mstp(link) => {
                let max_apdu = given.unwrap_or_else(|| link.capacity());
                link.check_max_apdu(max_apdu)?;
                Ok(max_apdu)
            }
            Self::Bip(_) | Self::Ipv6(_) | Self::Sc(_) | Self::Router(_) => {
                Ok(given.unwrap_or(MAX_APDU))
            }
        }
    }

    /// Before a start takes anything: bind what the transport will bind
    /// and let it go, so a port in use is refused with the objects still
    /// on the server. The real bind stays authoritative.
    pub(crate) fn probe(&self) -> PyResult<()> {
        match self {
            Self::Bip(link) => link.probe(),
            Self::Ipv6(_) | Self::Sc(_) | Self::Mstp(_) | Self::Router(_) => Ok(()),
        }
    }

    /// How many ports the router has that the node runs on; 0 on a link of
    /// its own.
    pub(crate) fn router_ports(&self) -> u8 {
        match self {
            Self::Router(link) => link.ports(),
            Self::Bip(_) | Self::Ipv6(_) | Self::Sc(_) | Self::Mstp(_) => 0,
        }
    }

    /// The largest APDU the link can receive, which the identity's is
    /// resolved against.
    pub(crate) fn capacity(&self, instance: u32) -> u16 {
        match self {
            Self::Bip(link) => BipTransport::new(link.interface, link.port, link.broadcast)
                .local_receive_apdu_capacity(),
            Self::Ipv6(link) => Bip6Transport::new(link.interface, link.port, Some(instance))
                .local_receive_apdu_capacity(),
            Self::Sc(_) => sc::CAPACITY,
            Self::Mstp(link) => link.capacity(),
            // Each port of a `BACnetRouter` here is a B/IP one, which
            // carries a full APDU.
            Self::Router(_) => MAX_APDU,
        }
    }

    /// Refuse the Network Port keywords, each with whether it was given, on
    /// a link whose node builds no Network Port object: MS/TP, and a
    /// router, whose ports are several, each on a network of its own. They
    /// would be taken and then do nothing (#2886).
    pub(super) fn check_port_keywords(&self, given: &[(&str, bool)]) -> PyResult<()> {
        let Some((name, _)) = given.iter().find(|(_, given)| *given) else {
            return Ok(());
        };
        match self {
            Self::Mstp(_) => Err(PyValueError::new_err(format!(
                "{name} describes a Network Port, and a node on MS/TP has none"
            ))),
            Self::Router(_) => Err(PyValueError::new_err(format!(
                "{name} describes a node's one Network Port, and a node on a router has one per \
                 router port: add each to node.server before the start, with \
                 add_bip_network_port(..., network_number=...)"
            ))),
            Self::Bip(_) | Self::Ipv6(_) | Self::Sc(_) => Ok(()),
        }
    }

    /// `identity` with the Network Port that stands for this link; as it
    /// is on MS/TP and on a router, which have none.
    pub(super) fn with_port(
        &self,
        identity: DeviceIdentity,
        instance: u32,
        network_number: u32,
    ) -> PyResult<DeviceIdentity> {
        let identity = match self {
            Self::Bip(link) => {
                identity.with_bip_port(instance, network_number, link.interface, link.port)
            }
            Self::Ipv6(link) => {
                identity.with_bip6_port(instance, network_number, link.interface, link.port)
            }
            Self::Sc(link) => {
                return super::identity::with_sc_port(
                    identity,
                    instance,
                    network_number,
                    link.settings.vmac(),
                    link.profile.clone(),
                );
            }
            Self::Mstp(_) | Self::Router(_) => Ok(identity),
        };
        identity.map_err(|error| PyValueError::new_err(error.to_string()))
    }

    /// Refuse a `registered_network_port` that can't be this link's: it
    /// must be the declared port, 1 to 255, on a concrete interface, and
    /// the node registers one on the IP links alone.
    pub(super) fn check_registered_port(&self, selected: u32, declared: u32) -> PyResult<()> {
        let concrete = match self {
            Self::Bip(link) => {
                !(link.interface.is_unspecified()
                    || link.interface.is_multicast()
                    || link.interface.is_broadcast()
                    || link.interface == link.broadcast)
            }
            Self::Ipv6(link) => !(link.interface.is_unspecified() || link.interface.is_multicast()),
            Self::Sc(_) | Self::Mstp(_) | Self::Router(_) => {
                return Err(PyValueError::new_err(
                    "registered_network_port needs a B/IP or B/IPv6 link: a node registers no \
                     Network Port on another",
                ));
            }
        };
        if !(1..=255).contains(&selected) || selected != declared || !concrete {
            return Err(PyValueError::new_err(
                "registered_network_port must select the declared 1..255 port on a concrete \
                 unicast interface",
            ));
        }
        Ok(())
    }

    /// What source Audit bindings are checked against on this link.
    pub(super) fn audit_link(&self, instance: u32) -> PyResult<AuditLink> {
        match self {
            Self::Bip(link) => Ok(AuditLink::Bip(link.broadcast)),
            Self::Ipv6(_) => bacnet_transport::bip6::vmac_from_device_instance(instance)
                .map(|vmac| AuditLink::Bip6(vmac.octets()))
                .map_err(|error| PyValueError::new_err(error.to_string())),
            Self::Sc(link) => Ok(AuditLink::Sc(link.settings.vmac())),
            Self::Mstp(link) => Ok(AuditLink::Mstp(link.station())),
            Self::Router(_) => Ok(AuditLink::Router),
        }
    }

    /// Open the link for one start of the Device `instance`, or of a silent
    /// node: the one step of a start that can wait, for a BACnet/SC hub's
    /// answer or for a router that is starting or closing. Nothing of the
    /// node's is in it, so a start that fails or is
    /// cancelled here still has every object. A BACnet/SC link is checked
    /// against the `server` it will carry, and runs the certificates that
    /// server's storage holds, before it dials (#2852).
    pub(crate) async fn open(
        &self,
        instance: Option<u32>,
        server: Option<crate::sc_port::ScPortStart<'_>>,
    ) -> PyResult<OpenedLink> {
        Ok(match self {
            Self::Bip(link) => OpenedLink::Bip(link.link()),
            Self::Ipv6(link) => OpenedLink::Ipv6(link.link()),
            Self::Sc(link) => {
                let open = link.open(instance, server).await?;
                OpenedLink::Sc(Box::new(
                    Prebuilt::new(open.transport).handles(open.handles),
                ))
            }
            Self::Mstp(link) => OpenedLink::Mstp(link.open()?),
            Self::Router(link) => OpenedLink::Router(Box::new(link.open().await?)),
        })
    }

    /// The running node's address: `"ip:port"` on B/IP, the VMAC as
    /// `"bip6:0x..."` on B/IPv6, which the node's client sends from, the
    /// VMAC the link connected with on BACnet/SC, the station on MS/TP, and
    /// on a router its address on its first port.
    pub(crate) async fn local_address(
        &self,
        running: &Running,
        client: &ClientInner,
    ) -> Option<String> {
        if let Self::Bip(_) = self {
            return running
                .bip_local_address()
                .map(|address| address.to_string());
        }
        let mac = client.local_mac().await?;
        match self {
            Self::Bip(_) => None,
            Self::Ipv6(_) => {
                let vmac = <[u8; 3]>::try_from(mac.as_slice()).ok()?;
                Some(bacnet_transport::bip6::format_vmac_text(Bip6Vmac::new(
                    vmac,
                )))
            }
            Self::Sc(_) => {
                // A hub that refuses the VMAC as a duplicate makes the link
                // take another, which only the link itself knows.
                let link = running.link().sc.as_ref();
                let connected = link.and_then(|link| link.connection_status().vmac);
                let vmac = connected.or_else(|| <[u8; 6]>::try_from(mac.as_slice()).ok())?;
                Some(vmac_text(&vmac))
            }
            Self::Mstp(_) => mac.first().map(ToString::to_string),
            // The application port's MAC is the longest of the router's,
            // the first among equals, and a `BACnetRouter` here has B/IP
            // ports alone: so it is the first port's, written as that
            // link writes one.
            Self::Router(_) => {
                let [a, b, c, d, high, low] = <[u8; 6]>::try_from(mac.as_slice()).ok()?;
                let address = Ipv4Addr::new(a, b, c, d);
                let port = u16::from_be_bytes([high, low]);
                Some(std::net::SocketAddrV4::new(address, port).to_string())
            }
        }
    }
}

impl OpenedLink {
    /// The unstarted transport of a client or server of its own, `instance`
    /// giving a B/IPv6 one its VMAC, and on BACnet/SC a receiver of the
    /// link's events, subscribed before anything starts it.
    pub(crate) fn transport(
        self,
        instance: Option<u32>,
    ) -> PyResult<(AppTransport, Option<broadcast::Receiver<ScEvent>>)> {
        let node = instance.map_or_else(LinkNode::silent, LinkNode::device);
        let opened = match self {
            Self::Bip(link) => link
                .open_now(node)
                .map(|open| (open.transport.into(), None)),
            Self::Ipv6(link) => link
                .open_now(node)
                .map(|open| (open.transport.into(), None)),
            Self::Sc(link) => link.open_now(node).map(|open| {
                let events = open.handles.sc.map(|link| link.connection_events());
                (open.transport.into(), events)
            }),
            Self::Mstp(link) => link
                .open_now(node)
                .map(|open| (open.transport.into(), None)),
            Self::Router(link) => link
                .open_now(node)
                .map(|open| (open.transport.into(), None)),
        };
        opened.map_err(crate::errors::to_py_err)
    }

    /// The Rust node for one start, on this link.
    pub(crate) async fn build(
        self,
        config: &NodeConfig,
        served: Option<Served>,
    ) -> Result<Session, bacnet_endpoint::StartError> {
        match self {
            Self::Bip(link) => {
                open(
                    bacnet_endpoint::Node::builder(link),
                    config,
                    served,
                    |builder, source| source.select(builder, Some, |_| None),
                )
                .await
            }
            Self::Ipv6(link) => {
                open(
                    bacnet_endpoint::Node::builder(link),
                    config,
                    served,
                    |builder, source| {
                        source.select(
                            builder,
                            |_| None,
                            |mac| <[u8; 3]>::try_from(mac.as_slice()).ok().map(Bip6Vmac::new),
                        )
                    },
                )
                .await
            }
            Self::Sc(link) => {
                open(
                    bacnet_endpoint::Node::builder(*link),
                    config,
                    served,
                    |builder, source| source.select(builder, |_| None, |mac| Some(mac.clone())),
                )
                .await
            }
            Self::Mstp(link) => {
                open(
                    bacnet_endpoint::Node::builder(link),
                    config,
                    served,
                    |builder, source| source.select(builder, |_| None, |mac| mac.first().copied()),
                )
                .await
            }
            Self::Router(link) => {
                open(
                    bacnet_endpoint::Node::builder(*link),
                    config,
                    served,
                    // Its bindings are all routed ones.
                    |builder, source| source.select(builder, |_| None, |_| None),
                )
                .await
            }
        }
    }
}

/// `vmac` as `"xx:xx:xx:xx:xx:xx"`, as the other calls write one.
fn vmac_text(vmac: &[u8; 6]) -> String {
    bacnet_ops::format::sc_port::vmac_text(vmac)
}
