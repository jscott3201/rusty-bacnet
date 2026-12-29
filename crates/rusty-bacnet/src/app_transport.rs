//! The transport under a Python `BACnetClient`, `BACnetServer` or
//! `BACnetNode`: a link of its own, or a `BACnetRouter`'s application port
//! (#2071, #3191).
//!
//! `AnyTransport` lives below `bacnet-network`, so it can't hold a
//! `RouterApplicationPort`. This enum holds either and passes each
//! `TransportPort` call to the one it holds.

use bacnet_network::router::RouterApplicationPort;
use bacnet_npdu::NpduLimits;
use bacnet_transport::any::AnyTransport;
use bacnet_transport::bip::BipTransport;
use bacnet_transport::port::{
    Bip6Port, BipPort, DataAttribute, GroupDestinations, ReceivedNpdu, TransportPort,
};
use bacnet_types::data_link::DataLink;
use bacnet_types::error::Error;
use tokio::sync::{mpsc, watch};

/// A Python stack's transport: a link it owns, or a router's application
/// port, whose router owns the links.
pub(crate) enum AppTransport {
    /// A B/IP, B/IPv6, BACnet/SC or MS/TP link of the stack's own.
    Link(AnyTransport),
    /// A running router's application port.
    Router(RouterApplicationPort),
    /// The shared test link, for a test to fail a stop where a real link
    /// would (#2637).
    #[cfg(test)]
    Test(Box<bacnet_transport::test_transport::TestTransport>),
}

impl AppTransport {
    /// The stack's own link, or `None` on a router.
    pub(crate) fn link(&self) -> Option<&AnyTransport> {
        match self {
            Self::Link(transport) => Some(transport),
            Self::Router(_) => None,
            #[cfg(test)]
            Self::Test(_) => None,
        }
    }
}

impl From<AnyTransport> for AppTransport {
    fn from(transport: AnyTransport) -> Self {
        Self::Link(transport)
    }
}

impl From<RouterApplicationPort> for AppTransport {
    fn from(port: RouterApplicationPort) -> Self {
        Self::Router(port)
    }
}

/// The links the client builders make, for their `build_into`.
macro_rules! from_link {
    ($($link:ty),*) => {$(
        impl From<$link> for AppTransport {
            fn from(transport: $link) -> Self {
                Self::Link(transport.into())
            }
        }
    )*};
}
from_link!(
    BipTransport,
    bacnet_transport::bip6::Bip6Transport,
    bacnet_transport::sc::ScTransport<bacnet_transport::sc_tls::TlsWebSocket>
);

impl<S: bacnet_transport::mstp::SerialPort> From<bacnet_transport::mstp::MstpTransport<S>>
    for AppTransport
{
    /// The serial port is boxed, so the link is the one a standalone MS/TP
    /// client has.
    fn from(transport: bacnet_transport::mstp::MstpTransport<S>) -> Self {
        Self::Link(transport.into())
    }
}

/// Pass a call to the transport either variant holds.
macro_rules! each {
    ($self:ident, $t:ident => $call:expr) => {
        match $self {
            AppTransport::Link($t) => $call,
            AppTransport::Router($t) => $call,
            #[cfg(test)]
            AppTransport::Test($t) => $call,
        }
    };
}

impl TransportPort for AppTransport {
    /// A router's application port has no data link of its own, so it
    /// answers `None`.
    fn data_link(&self) -> Option<DataLink> {
        self.link()?.data_link()
    }

    fn attached_networks(&self) -> &[u16] {
        each!(self, t => t.attached_networks())
    }

    fn attached_data_links(&self) -> &[DataLink] {
        each!(self, t => t.attached_data_links())
    }

    fn bip_transport(&self) -> Option<&BipTransport> {
        self.link()?.bip_transport()
    }

    fn bip6_transport(&self) -> Option<&bacnet_transport::bip6::Bip6Transport> {
        self.link()?.bip6_transport()
    }

    fn bip_broadcast_endpoint(&self) -> Option<std::net::SocketAddrV4> {
        each!(self, t => t.bip_broadcast_endpoint())
    }

    fn supports_local_nonrouter_number_controls(&self) -> bool {
        each!(self, t => t.supports_local_nonrouter_number_controls())
    }

    fn bip_port(&self) -> Option<BipPort> {
        each!(self, t => t.bip_port())
    }

    fn bip6_port(&self) -> Option<Bip6Port> {
        each!(self, t => t.bip6_port())
    }

    /// Only a BACnet/SC link of the stack's own lends its port a view; a
    /// router's SC port is the router's.
    fn sc_port_status(&self) -> Option<std::sync::Arc<dyn bacnet_types::sc_port::ScPortStatus>> {
        self.link()?.sc_port_status()
    }

    fn retain_network_port_lease(&mut self, lease: std::sync::Arc<()>) -> Result<(), Error> {
        each!(self, t => t.retain_network_port_lease(lease))
    }

    fn prepare_for_routing(&mut self) {
        each!(self, t => t.prepare_for_routing());
    }

    async fn start(&mut self) -> Result<mpsc::Receiver<ReceivedNpdu>, Error> {
        each!(self, t => t.start().await)
    }

    async fn stop(&self) -> Result<(), Error> {
        each!(self, t => t.stop().await)
    }

    fn abort(&self) {
        each!(self, t => t.abort());
    }

    fn closed_on_purpose(&self) -> bool {
        each!(self, t => t.closed_on_purpose())
    }

    async fn send_unicast(&self, npdu: &[u8], mac: &[u8]) -> Result<(), Error> {
        each!(self, t => t.send_unicast(npdu, mac).await)
    }

    async fn send_unicast_with_data_attributes(
        &self,
        npdu: &[u8],
        mac: &[u8],
        data_attributes: &[DataAttribute],
    ) -> Result<(), Error> {
        each!(self, t => t.send_unicast_with_data_attributes(npdu, mac, data_attributes).await)
    }

    async fn send_broadcast(&self, npdu: &[u8]) -> Result<(), Error> {
        each!(self, t => t.send_broadcast(npdu).await)
    }

    async fn send_broadcast_with_data_attributes(
        &self,
        npdu: &[u8],
        data_attributes: &[DataAttribute],
    ) -> Result<(), Error> {
        each!(self, t => t.send_broadcast_with_data_attributes(npdu, data_attributes).await)
    }

    fn local_mac(&self) -> &[u8] {
        each!(self, t => t.local_mac())
    }

    fn local_receive_apdu_capacity(&self) -> u16 {
        each!(self, t => t.local_receive_apdu_capacity())
    }

    fn egress_apdu_limit(&self) -> u16 {
        each!(self, t => t.egress_apdu_limit())
    }

    fn max_npdu(&self) -> NpduLimits {
        each!(self, t => t.max_npdu())
    }

    fn max_npdu_changes(&self) -> Option<watch::Receiver<NpduLimits>> {
        each!(self, t => t.max_npdu_changes())
    }

    fn link_returns(&self) -> Option<watch::Receiver<u64>> {
        each!(self, t => t.link_returns())
    }

    fn is_broadcast_mac(&self, mac: &[u8]) -> bool {
        each!(self, t => t.is_broadcast_mac(mac))
    }

    fn is_group_destination(&self, mac: &[u8]) -> bool {
        each!(self, t => t.is_group_destination(mac))
    }

    fn group_destinations(&self) -> GroupDestinations {
        each!(self, t => t.group_destinations())
    }

    fn local_broadcast_destinations(&self) -> GroupDestinations {
        each!(self, t => t.local_broadcast_destinations())
    }
}
