//! [`Bip6Link`]: the BACnet/IPv6 link spec.

use std::net::Ipv6Addr;
use std::sync::Arc;

use bacnet_types::MacAddr;
use bacnet_types::data_link::DataLink;
use bacnet_types::error::Error;

use super::{LinkHandles, LinkNode, LinkSpec, OpenLink};
use crate::bbmd_lookup::BbmdResolver;
use crate::bip6::{Bip6ForeignDeviceConfig, Bip6Transport, Bip6Vmac};

/// A BACnet/IPv6 link: one UDP socket, as a normal node or a foreign
/// device.
///
/// The link has no Device instance of its own. Its VMAC comes from the
/// node: [`LinkNode::device_instance`] gives the three octets (Clause
/// H.7.2), and a node without one takes a random VMAC at start, so a node's
/// VMAC cannot disagree with its identity.
///
/// ```
/// use std::net::Ipv6Addr;
///
/// use bacnet_transport::link::{Bip6Link, LinkNode};
///
/// let open = Bip6Link::new(Ipv6Addr::LOCALHOST, 0).open_now(LinkNode::device(1001))?;
/// assert!(open.handles.frame_tap.is_some());
/// # Ok::<(), bacnet_types::error::Error>(())
/// ```
#[must_use = "a link spec does nothing until it is opened"]
#[derive(Clone)]
pub struct Bip6Link {
    interface: Ipv6Addr,
    port: u16,
    share_wildcard_port: bool,
    foreign_device: Option<Bip6ForeignDeviceConfig>,
    release_previous_bbmd: bool,
    bbmd_resolver: Option<Arc<dyn BbmdResolver>>,
}

impl Bip6Link {
    /// A B/IPv6 link on `interface` and `port`: [`Bip6Transport::new`]'s
    /// first two arguments. Port 0 asks the OS for one.
    pub fn new(interface: Ipv6Addr, port: u16) -> Self {
        Self {
            interface,
            port,
            share_wildcard_port: false,
            foreign_device: None,
            release_previous_bbmd: false,
            bbmd_resolver: None,
        }
    }

    /// Share an explicitly requested port with other sockets on this host
    /// that bind it the same way; off by default. See
    /// [`Bip6Transport::set_share_wildcard_port`].
    pub fn share_wildcard_port(mut self, enabled: bool) -> Self {
        self.share_wildcard_port = enabled;
        self
    }

    /// Register with a BBMD as a foreign device. See
    /// [`Bip6Transport::register_as_foreign_device`].
    pub fn foreign_device(mut self, config: Bip6ForeignDeviceConfig) -> Self {
        self.foreign_device = Some(config);
        self
    }

    /// After a move to another BBMD, ask the one left behind to delete this
    /// device's entry; off by default. See
    /// [`Bip6Transport::set_release_previous_bbmd`]. It means nothing
    /// without [`foreign_device`](Self::foreign_device), so
    /// [`validate`](LinkSpec::validate) refuses it alone.
    pub fn release_previous_bbmd(mut self, release: bool) -> Self {
        self.release_previous_bbmd = release;
        self
    }

    /// Look up a BBMD named by host name with `resolver` instead of the
    /// system's. See [`Bip6Transport::set_bbmd_resolver`].
    pub fn bbmd_resolver(mut self, resolver: Arc<dyn BbmdResolver>) -> Self {
        self.bbmd_resolver = Some(resolver);
        self
    }

    fn check(&self) -> Result<(), Error> {
        if self.release_previous_bbmd && self.foreign_device.is_none() {
            return Err(Error::invalid_config(
                "B/IPv6 link: release_previous_bbmd needs foreign_device(); \
                 alone it would be ignored",
            ));
        }
        Ok(())
    }

    /// Open the link without waiting: the unstarted transport with every
    /// setting applied, and its frame tap. No socket is bound until the
    /// transport starts.
    ///
    /// # Errors
    ///
    /// What [`validate`](LinkSpec::validate) refuses.
    pub fn open_now(self, node: LinkNode<'_>) -> Result<OpenLink<Bip6Transport>, Error> {
        self.check()?;
        let mut transport = Bip6Transport::new(self.interface, self.port, node.device_instance());
        transport.set_share_wildcard_port(self.share_wildcard_port);
        if let Some(foreign) = self.foreign_device {
            transport.register_as_foreign_device(foreign);
        }
        transport.set_release_previous_bbmd(self.release_previous_bbmd);
        if let Some(resolver) = self.bbmd_resolver {
            transport.set_bbmd_resolver(resolver);
        }
        let handles = LinkHandles {
            frame_tap: Some(transport.frame_tap().clone()),
            ..LinkHandles::default()
        };
        Ok(OpenLink::new(transport, handles))
    }
}

impl super::Sealed for Bip6Link {}

impl LinkSpec for Bip6Link {
    type Transport = Bip6Transport;
    type Peer = Bip6Vmac;

    fn validate(&self, _node: LinkNode<'_>) -> Result<(), Error> {
        self.check()
    }

    fn open(
        self,
        node: LinkNode<'_>,
    ) -> impl Future<Output = Result<OpenLink<Bip6Transport>, Error>> + Send + use<> {
        std::future::ready(self.open_now(node))
    }

    /// `None`: the VMAC is not known until the transport starts.
    fn binding_reference(&self) -> Option<Bip6Vmac> {
        None
    }

    fn data_link(&self) -> Option<DataLink> {
        Some(DataLink::Bip6)
    }

    fn peer_mac(peer: &Bip6Vmac) -> MacAddr {
        MacAddr::from_slice(&peer.octets())
    }
}
