//! [`BipLink`]: the BACnet/IP link spec.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::Arc;

use bacnet_types::MacAddr;
use bacnet_types::data_link::DataLink;
use bacnet_types::error::Error;

use super::{BipHandles, LinkHandles, LinkNode, LinkSpec, OpenLink};
use crate::bbmd_lookup::BbmdResolver;
use crate::bip::{BipMode, BipMulticast, BipTransport};

/// A BACnet/IP link: one UDP socket, as a normal node, a foreign device or
/// a BBMD.
///
/// The settings are [`BipTransport`]'s, applied in one order before the
/// transport is handed out. A B/IP link agrees on nothing with the node's
/// identity, so [`LinkNode`] is not read.
///
/// ```
/// use std::net::Ipv4Addr;
///
/// use bacnet_transport::link::{BipLink, LinkNode};
///
/// let open = BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::LOCALHOST)
///     .share_wildcard_port(true)
///     .open_now(LinkNode::silent())?;
/// let _tables = open.handles.bip.expect("a B/IP link").tables;
/// # Ok::<(), bacnet_types::error::Error>(())
/// ```
#[must_use = "a link spec does nothing until it is opened"]
#[derive(Clone)]
pub struct BipLink {
    interface: Ipv4Addr,
    port: u16,
    broadcast_address: Ipv4Addr,
    share_port_by_address: bool,
    share_wildcard_port: bool,
    mode: BipMode,
    multicast: Option<BipMulticast>,
    release_previous_bbmd: bool,
    bbmd_resolver: Option<Arc<dyn BbmdResolver>>,
}

impl BipLink {
    /// A B/IP link on `interface` and `port`, broadcasting to
    /// `broadcast_address`: [`BipTransport::new`]'s three arguments. Port 0
    /// asks the OS for one.
    pub fn new(interface: Ipv4Addr, port: u16, broadcast_address: Ipv4Addr) -> Self {
        Self {
            interface,
            port,
            broadcast_address,
            share_port_by_address: false,
            share_wildcard_port: false,
            mode: BipMode::Normal,
            multicast: None,
            release_previous_bbmd: false,
            bbmd_resolver: None,
        }
    }

    /// Bind the interface address itself, so nodes on other addresses of
    /// this host can share the port; off by default. With port 0
    /// the system picks one free on that address. See
    /// [`BipTransport::set_share_port_by_address`].
    pub fn share_port_by_address(mut self, enabled: bool) -> Self {
        self.share_port_by_address = enabled;
        self
    }

    /// Share an explicitly requested port with other sockets on this host
    /// that bind it the same way; off by default. See
    /// [`BipTransport::set_share_wildcard_port`].
    pub fn share_wildcard_port(mut self, enabled: bool) -> Self {
        self.share_wildcard_port = enabled;
        self
    }

    /// The B/IP mode: a normal node (the default), a foreign device or a
    /// BBMD. See [`BipTransport::set_mode`].
    pub fn mode(mut self, mode: BipMode) -> Self {
        self.mode = mode;
        self
    }

    /// Make the node a B/IP-M member of `multicast`'s group, or with `None`
    /// (the default) not. [`validate`](LinkSpec::validate) refuses a group
    /// [`BipTransport::set_multicast`] refuses.
    pub fn multicast(mut self, multicast: Option<BipMulticast>) -> Self {
        self.multicast = multicast;
        self
    }

    /// As a foreign device, ask a BBMD left behind to delete this device's
    /// entry; off by default. See
    /// [`BipTransport::set_release_previous_bbmd`]: in another mode it is
    /// ignored, with a warning.
    pub fn release_previous_bbmd(mut self, release: bool) -> Self {
        self.release_previous_bbmd = release;
        self
    }

    /// Look up a BBMD named by host name with `resolver` instead of the
    /// system's. See [`BipTransport::set_bbmd_resolver`].
    pub fn bbmd_resolver(mut self, resolver: Arc<dyn BbmdResolver>) -> Self {
        self.bbmd_resolver = Some(resolver);
        self
    }

    /// The multicast group's refusal, the one check a B/IP link can fail
    /// before its socket is bound.
    fn check(&self) -> Result<(), Error> {
        match self
            .multicast
            .and_then(|group| group.refusal_on(self.interface, self.port))
        {
            Some(refused) => Err(Error::invalid_config(refused)),
            None => Ok(()),
        }
    }

    /// Open the link without waiting: the unstarted transport with every
    /// setting applied, and its BVLC status, table reader and frame tap.
    /// No socket is bound until the transport starts.
    ///
    /// # Errors
    ///
    /// What [`validate`](LinkSpec::validate) refuses.
    pub fn open_now(self, _node: LinkNode<'_>) -> Result<OpenLink<BipTransport>, Error> {
        self.check()?;
        let mut transport = BipTransport::new(self.interface, self.port, self.broadcast_address);
        transport.set_share_port_by_address(self.share_port_by_address);
        transport.set_share_wildcard_port(self.share_wildcard_port);
        transport.set_mode(self.mode);
        if self.release_previous_bbmd {
            transport.set_release_previous_bbmd(true);
        }
        if let Some(resolver) = self.bbmd_resolver {
            transport.set_bbmd_resolver(resolver);
        }
        transport.set_multicast(self.multicast)?;
        let handles = LinkHandles {
            bip: Some(BipHandles::new(
                transport.bvlc_client_status(),
                transport.bvlc_table_reader(),
            )),
            frame_tap: Some(transport.frame_tap().clone()),
            ..LinkHandles::default()
        };
        Ok(OpenLink::new(transport, handles))
    }
}

impl super::Sealed for BipLink {}

impl LinkSpec for BipLink {
    type Transport = BipTransport;
    type Peer = SocketAddrV4;

    fn validate(&self, _node: LinkNode<'_>) -> Result<(), Error> {
        self.check()
    }

    fn open(
        self,
        node: LinkNode<'_>,
    ) -> impl Future<Output = Result<OpenLink<BipTransport>, Error>> + Send + use<> {
        std::future::ready(self.open_now(node))
    }

    /// The broadcast address at the link's port: a binding may not name it.
    fn binding_reference(&self) -> Option<SocketAddrV4> {
        Some(SocketAddrV4::new(self.broadcast_address, self.port))
    }

    fn data_link(&self) -> Option<DataLink> {
        Some(DataLink::Bip)
    }

    fn peer_mac(peer: &SocketAddrV4) -> MacAddr {
        let mut mac = MacAddr::new();
        mac.extend_from_slice(&peer.ip().octets());
        mac.extend_from_slice(&peer.port().to_be_bytes());
        mac
    }
}
