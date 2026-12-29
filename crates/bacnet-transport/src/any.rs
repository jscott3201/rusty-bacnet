//! Type-erased transport for mixed-transport routing.
//!
//! [`AnyTransport`] wraps all supported BACnet transport types, enabling
//! a single router to manage heterogeneous ports (e.g., BIP + MS/TP).

use bacnet_types::data_link::DataLink;
use bacnet_types::error::Error;
use tokio::sync::mpsc;

use crate::bip::BipTransport;
#[cfg(feature = "ipv6")]
use crate::bip6::Bip6Transport;
use crate::loopback::LoopbackTransport;
use crate::mstp::{BoxedSerial, MstpTransport, SerialPort};
use crate::port::{DataAttribute, ReceivedNpdu, TransportPort};

#[cfg(all(feature = "ethernet", target_os = "linux"))]
use crate::ethernet::EthernetTransport;

#[cfg(feature = "sc-tls")]
use crate::sc::ScTransport;
#[cfg(feature = "sc-tls")]
use crate::sc_tls::TlsWebSocket;

/// A transport that can be any supported BACnet transport type.
///
/// Enables mixed-transport routing (e.g., BIP + MS/TP on the same router).
///
/// Variants depend on enabled transport features, which other dependencies can
/// also enable. Outside `bacnet-transport`, include a fallback arm so matching
/// remains valid when additional variants become available. Existing variants
/// can still be constructed directly:
///
/// ```
/// use bacnet_transport::{any::AnyTransport, loopback::LoopbackTransport};
///
/// let (port, _peer) = LoopbackTransport::pair(vec![1], vec![2]);
/// let transport = AnyTransport::Loopback(port);
/// let name = match &transport {
///     AnyTransport::Bip(_) => "B/IP",
///     _ => "another transport",
/// };
/// assert_eq!(name, "another transport");
/// ```
///
/// Even listing every currently enabled variant needs a fallback externally:
///
/// ```compile_fail,E0004
/// use bacnet_transport::any::AnyTransport;
///
/// fn transport_name(transport: &AnyTransport) -> &'static str {
///     match transport {
///         AnyTransport::Bip(_) => "B/IP",
///         AnyTransport::Mstp(_) => "MS/TP",
///         #[cfg(feature = "ipv6")]
///         AnyTransport::Bip6(_) => "B/IPv6",
///         #[cfg(all(feature = "ethernet", target_os = "linux"))]
///         AnyTransport::Ethernet(_) => "Ethernet",
///         #[cfg(feature = "sc-tls")]
///         AnyTransport::Sc(_) => "BACnet/SC",
///         AnyTransport::Loopback(_) => "loopback",
///     }
/// }
/// ```
#[non_exhaustive]
pub enum AnyTransport {
    /// BACnet/IP over UDP. Boxed, like `Sc`, because it is several times larger
    /// than the other variants.
    Bip(Box<BipTransport>),
    /// MS/TP over RS-485, over any [`SerialPort`] boxed as a
    /// [`BoxedSerial`]. Converting an [`MstpTransport`] with
    /// [`From`] boxes its port.
    Mstp(MstpTransport<BoxedSerial>),
    /// BACnet/IPv6 over UDP.
    #[cfg(feature = "ipv6")]
    Bip6(Bip6Transport),
    /// BACnet Ethernet over raw LLC frames (Linux only).
    #[cfg(all(feature = "ethernet", target_os = "linux"))]
    Ethernet(EthernetTransport),
    /// BACnet/SC over TLS WebSocket.
    #[cfg(feature = "sc-tls")]
    Sc(Box<ScTransport<TlsWebSocket>>),
    /// In-process loopback (for gateway client/server composition).
    Loopback(LoopbackTransport),
}

impl TransportPort for AnyTransport {
    fn data_link(&self) -> Option<DataLink> {
        Some(self.link())
    }

    fn bip_transport(&self) -> Option<&BipTransport> {
        match self {
            Self::Bip(transport) => Some(transport),
            _ => None,
        }
    }

    #[cfg(feature = "ipv6")]
    fn bip6_transport(&self) -> Option<&Bip6Transport> {
        match self {
            Self::Bip6(transport) => Some(transport),
            _ => None,
        }
    }

    fn attached_networks(&self) -> &[u16] {
        match self {
            Self::Bip(t) => t.attached_networks(),
            Self::Mstp(t) => t.attached_networks(),
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.attached_networks(),
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.attached_networks(),
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.attached_networks(),
            Self::Loopback(t) => t.attached_networks(),
        }
    }

    fn attached_data_links(&self) -> &[DataLink] {
        match self {
            Self::Bip(t) => t.attached_data_links(),
            Self::Mstp(t) => t.attached_data_links(),
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.attached_data_links(),
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.attached_data_links(),
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.attached_data_links(),
            Self::Loopback(t) => t.attached_data_links(),
        }
    }

    fn supports_local_nonrouter_number_controls(&self) -> bool {
        match self {
            Self::Bip(t) => t.supports_local_nonrouter_number_controls(),
            Self::Mstp(t) => t.supports_local_nonrouter_number_controls(),
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.supports_local_nonrouter_number_controls(),
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.supports_local_nonrouter_number_controls(),
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.supports_local_nonrouter_number_controls(),
            Self::Loopback(t) => t.supports_local_nonrouter_number_controls(),
        }
    }

    fn retain_network_port_lease(&mut self, lease: std::sync::Arc<()>) -> Result<(), Error> {
        match self {
            Self::Bip(transport) => transport.retain_network_port_lease(lease),
            #[cfg(feature = "ipv6")]
            Self::Bip6(transport) => transport.retain_network_port_lease(lease),
            _ => Err(Error::unsupported(
                "registered ports require B/IP or B/IPv6",
            )),
        }
    }
    fn bip_port(&self) -> Option<crate::port::BipPort> {
        match self {
            Self::Bip(transport) => transport.bip_port(),
            _ => None,
        }
    }
    fn bip6_port(&self) -> Option<crate::port::Bip6Port> {
        match self {
            #[cfg(feature = "ipv6")]
            Self::Bip6(transport) => transport.bip6_port(),
            _ => None,
        }
    }
    fn sc_port_status(&self) -> Option<std::sync::Arc<dyn bacnet_types::sc_port::ScPortStatus>> {
        match self {
            #[cfg(feature = "sc-tls")]
            Self::Sc(transport) => transport.sc_port_status(),
            _ => None,
        }
    }
    fn bip_broadcast_endpoint(&self) -> Option<std::net::SocketAddrV4> {
        match self {
            Self::Bip(transport) => transport.bip_broadcast_endpoint(),
            _ => None,
        }
    }
    fn prepare_for_routing(&mut self) {
        match self {
            Self::Bip(t) => t.prepare_for_routing(),
            Self::Mstp(t) => t.prepare_for_routing(),
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.prepare_for_routing(),
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.prepare_for_routing(),
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.prepare_for_routing(),
            Self::Loopback(t) => t.prepare_for_routing(),
        }
    }
    async fn start(&mut self) -> Result<mpsc::Receiver<ReceivedNpdu>, Error> {
        match self {
            Self::Bip(t) => t.start().await,
            Self::Mstp(t) => t.start().await,
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.start().await,
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.start().await,
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.start().await,
            Self::Loopback(t) => t.start().await,
        }
    }

    async fn stop(&self) -> Result<(), Error> {
        match self {
            Self::Bip(t) => t.stop().await,
            Self::Mstp(t) => t.stop().await,
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.stop().await,
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.stop().await,
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.stop().await,
            Self::Loopback(t) => t.stop().await,
        }
    }

    fn abort(&self) {
        match self {
            Self::Bip(t) => t.abort(),
            Self::Mstp(t) => t.abort(),
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.abort(),
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.abort(),
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.abort(),
            Self::Loopback(t) => t.abort(),
        }
    }

    fn closed_on_purpose(&self) -> bool {
        match self {
            Self::Bip(t) => t.closed_on_purpose(),
            Self::Mstp(t) => t.closed_on_purpose(),
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.closed_on_purpose(),
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.closed_on_purpose(),
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.closed_on_purpose(),
            Self::Loopback(t) => t.closed_on_purpose(),
        }
    }

    async fn send_unicast(&self, npdu: &[u8], mac: &[u8]) -> Result<(), Error> {
        match self {
            Self::Bip(t) => t.send_unicast(npdu, mac).await,
            Self::Mstp(t) => t.send_unicast(npdu, mac).await,
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.send_unicast(npdu, mac).await,
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.send_unicast(npdu, mac).await,
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.send_unicast(npdu, mac).await,
            Self::Loopback(t) => t.send_unicast(npdu, mac).await,
        }
    }

    async fn send_unicast_with_data_attributes(
        &self,
        npdu: &[u8],
        mac: &[u8],
        data_attributes: &[DataAttribute],
    ) -> Result<(), Error> {
        match self {
            Self::Bip(t) => {
                t.send_unicast_with_data_attributes(npdu, mac, data_attributes)
                    .await
            }
            Self::Mstp(t) => {
                t.send_unicast_with_data_attributes(npdu, mac, data_attributes)
                    .await
            }
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => {
                t.send_unicast_with_data_attributes(npdu, mac, data_attributes)
                    .await
            }
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => {
                t.send_unicast_with_data_attributes(npdu, mac, data_attributes)
                    .await
            }
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => {
                t.send_unicast_with_data_attributes(npdu, mac, data_attributes)
                    .await
            }
            Self::Loopback(t) => {
                t.send_unicast_with_data_attributes(npdu, mac, data_attributes)
                    .await
            }
        }
    }

    async fn send_broadcast(&self, npdu: &[u8]) -> Result<(), Error> {
        match self {
            Self::Bip(t) => t.send_broadcast(npdu).await,
            Self::Mstp(t) => t.send_broadcast(npdu).await,
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.send_broadcast(npdu).await,
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.send_broadcast(npdu).await,
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.send_broadcast(npdu).await,
            Self::Loopback(t) => t.send_broadcast(npdu).await,
        }
    }

    async fn send_broadcast_with_data_attributes(
        &self,
        npdu: &[u8],
        data_attributes: &[DataAttribute],
    ) -> Result<(), Error> {
        match self {
            Self::Bip(t) => {
                t.send_broadcast_with_data_attributes(npdu, data_attributes)
                    .await
            }
            Self::Mstp(t) => {
                t.send_broadcast_with_data_attributes(npdu, data_attributes)
                    .await
            }
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => {
                t.send_broadcast_with_data_attributes(npdu, data_attributes)
                    .await
            }
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => {
                t.send_broadcast_with_data_attributes(npdu, data_attributes)
                    .await
            }
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => {
                t.send_broadcast_with_data_attributes(npdu, data_attributes)
                    .await
            }
            Self::Loopback(t) => {
                t.send_broadcast_with_data_attributes(npdu, data_attributes)
                    .await
            }
        }
    }

    fn local_receive_apdu_capacity(&self) -> u16 {
        match self {
            Self::Bip(t) => t.local_receive_apdu_capacity(),
            Self::Mstp(t) => t.local_receive_apdu_capacity(),
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.local_receive_apdu_capacity(),
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.local_receive_apdu_capacity(),
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.local_receive_apdu_capacity(),
            Self::Loopback(t) => t.local_receive_apdu_capacity(),
        }
    }

    fn local_mac(&self) -> &[u8] {
        match self {
            Self::Bip(t) => t.local_mac(),
            Self::Mstp(t) => t.local_mac(),
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.local_mac(),
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.local_mac(),
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.local_mac(),
            Self::Loopback(t) => t.local_mac(),
        }
    }

    fn egress_apdu_limit(&self) -> u16 {
        match self {
            Self::Bip(t) => t.egress_apdu_limit(),
            Self::Mstp(t) => t.egress_apdu_limit(),
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.egress_apdu_limit(),
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.egress_apdu_limit(),
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.egress_apdu_limit(),
            Self::Loopback(t) => t.egress_apdu_limit(),
        }
    }

    fn max_npdu(&self) -> bacnet_npdu::NpduLimits {
        match self {
            Self::Bip(t) => t.max_npdu(),
            Self::Mstp(t) => t.max_npdu(),
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.max_npdu(),
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.max_npdu(),
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.max_npdu(),
            Self::Loopback(t) => t.max_npdu(),
        }
    }

    fn max_npdu_changes(&self) -> Option<tokio::sync::watch::Receiver<bacnet_npdu::NpduLimits>> {
        match self {
            Self::Bip(t) => t.max_npdu_changes(),
            Self::Mstp(t) => t.max_npdu_changes(),
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.max_npdu_changes(),
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.max_npdu_changes(),
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.max_npdu_changes(),
            Self::Loopback(t) => t.max_npdu_changes(),
        }
    }

    fn link_returns(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        match self {
            Self::Bip(t) => t.link_returns(),
            Self::Mstp(t) => t.link_returns(),
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.link_returns(),
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.link_returns(),
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.link_returns(),
            Self::Loopback(t) => t.link_returns(),
        }
    }

    fn is_broadcast_mac(&self, mac: &[u8]) -> bool {
        match self {
            Self::Bip(t) => t.is_broadcast_mac(mac),
            Self::Mstp(t) => t.is_broadcast_mac(mac),
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.is_broadcast_mac(mac),
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.is_broadcast_mac(mac),
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.is_broadcast_mac(mac),
            Self::Loopback(t) => t.is_broadcast_mac(mac),
        }
    }

    fn is_group_destination(&self, mac: &[u8]) -> bool {
        match self {
            Self::Bip(t) => t.is_group_destination(mac),
            Self::Mstp(t) => t.is_group_destination(mac),
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.is_group_destination(mac),
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.is_group_destination(mac),
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.is_group_destination(mac),
            Self::Loopback(t) => t.is_group_destination(mac),
        }
    }

    fn local_broadcast_destinations(&self) -> crate::port::GroupDestinations {
        match self {
            Self::Bip(t) => t.local_broadcast_destinations(),
            Self::Mstp(t) => t.local_broadcast_destinations(),
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.local_broadcast_destinations(),
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.local_broadcast_destinations(),
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.local_broadcast_destinations(),
            Self::Loopback(t) => t.local_broadcast_destinations(),
        }
    }

    fn group_destinations(&self) -> crate::port::GroupDestinations {
        match self {
            Self::Bip(t) => t.group_destinations(),
            Self::Mstp(t) => t.group_destinations(),
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => t.group_destinations(),
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => t.group_destinations(),
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => t.group_destinations(),
            Self::Loopback(t) => t.group_destinations(),
        }
    }
}

impl AnyTransport {
    /// The data link this variant carries.
    fn link(&self) -> DataLink {
        match self {
            Self::Bip(_) => DataLink::Bip,
            Self::Mstp(_) => DataLink::Mstp,
            #[cfg(feature = "ipv6")]
            Self::Bip6(_) => DataLink::Bip6,
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(_) => DataLink::Ethernet,
            #[cfg(feature = "sc-tls")]
            Self::Sc(_) => DataLink::Sc,
            Self::Loopback(_) => DataLink::Loopback,
        }
    }

    /// The variant's frame tap (see [`crate::tap`]): B/IP, B/IPv6,
    /// BACnet/SC, MS/TP and Ethernet have one; loopback, which is no data
    /// link, gives `None`.
    pub fn frame_tap(&self) -> Option<&crate::tap::FrameTap> {
        match self {
            Self::Bip(t) => Some(t.frame_tap()),
            Self::Mstp(t) => Some(t.frame_tap()),
            #[cfg(feature = "ipv6")]
            Self::Bip6(t) => Some(t.frame_tap()),
            #[cfg(all(feature = "ethernet", target_os = "linux"))]
            Self::Ethernet(t) => Some(t.frame_tap()),
            #[cfg(feature = "sc-tls")]
            Self::Sc(t) => Some(t.frame_tap()),
            Self::Loopback(_) => None,
        }
    }
}

impl From<BipTransport> for AnyTransport {
    fn from(t: BipTransport) -> Self {
        Self::Bip(Box::new(t))
    }
}

impl<S: SerialPort> From<MstpTransport<S>> for AnyTransport {
    fn from(t: MstpTransport<S>) -> Self {
        Self::Mstp(t.into_boxed())
    }
}

#[cfg(feature = "ipv6")]
impl From<Bip6Transport> for AnyTransport {
    fn from(t: Bip6Transport) -> Self {
        Self::Bip6(t)
    }
}

#[cfg(all(feature = "ethernet", target_os = "linux"))]
impl From<EthernetTransport> for AnyTransport {
    fn from(t: EthernetTransport) -> Self {
        Self::Ethernet(t)
    }
}

#[cfg(feature = "sc-tls")]
impl From<ScTransport<TlsWebSocket>> for AnyTransport {
    fn from(t: ScTransport<TlsWebSocket>) -> Self {
        Self::Sc(Box::new(t))
    }
}

impl From<LoopbackTransport> for AnyTransport {
    fn from(t: LoopbackTransport) -> Self {
        Self::Loopback(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mstp::{LoopbackSerial, MstpConfig};
    use std::net::Ipv4Addr;

    /// Each link reports its kind bare and through the mixed transport, and
    /// the typed accessors reach the concrete B/IP and B/IPv6 transports
    /// through it (#2560).
    #[test]
    fn the_kind_and_the_typed_accessors_survive_the_wrapper() {
        let bip = BipTransport::new(Ipv4Addr::LOCALHOST, 47808, Ipv4Addr::BROADCAST);
        assert_eq!(bip.data_link(), Some(DataLink::Bip));
        assert!(bip.bip_transport().is_some());
        let any: AnyTransport = bip.into();
        assert_eq!(any.data_link(), Some(DataLink::Bip));
        assert!(any.bip_transport().is_some());

        let (serial, _) = LoopbackSerial::pair();
        let mstp = MstpTransport::new(serial, MstpConfig::default());
        assert_eq!(mstp.data_link(), Some(DataLink::Mstp));
        assert!(mstp.bip_transport().is_none());
        let any: AnyTransport = mstp.into();
        assert_eq!(any.data_link(), Some(DataLink::Mstp));
        assert!(any.bip_transport().is_none());

        let (loopback, _) = LoopbackTransport::pair(vec![1], vec![2]);
        assert_eq!(loopback.data_link(), Some(DataLink::Loopback));
        #[cfg(feature = "ipv6")]
        {
            let bip6 = Bip6Transport::new(std::net::Ipv6Addr::LOCALHOST, 47808, None);
            assert_eq!(bip6.data_link(), Some(DataLink::Bip6));
            assert!(bip6.bip6_transport().is_some());
            let any: AnyTransport = bip6.into();
            assert_eq!(any.data_link(), Some(DataLink::Bip6));
            assert!(any.bip6_transport().is_some());
            assert!(any.bip_transport().is_none());
        }
    }

    #[test]
    fn any_transport_bip_local_mac() {
        let bip = BipTransport::new(Ipv4Addr::LOCALHOST, 47808, Ipv4Addr::BROADCAST);
        let any: AnyTransport = AnyTransport::Bip(Box::new(bip));
        assert_eq!(any.local_mac().len(), 6);
        assert!(any.supports_local_nonrouter_number_controls());
    }

    #[test]
    fn any_transport_bip_max_apdu() {
        let bip = BipTransport::new(Ipv4Addr::LOCALHOST, 47808, Ipv4Addr::BROADCAST);
        let any: AnyTransport = AnyTransport::Bip(Box::new(bip));
        assert_eq!(any.egress_apdu_limit(), 1476);
        assert_eq!(any.local_receive_apdu_capacity(), 1476);
    }

    #[test]
    fn any_transport_mstp_local_mac() {
        let (serial, _) = LoopbackSerial::pair();
        let config = MstpConfig {
            this_station: 42,
            max_master: 127,
            max_info_frames: 1,
            baud_rate: 9600,
            ..MstpConfig::default()
        };
        let mstp = MstpTransport::new(serial, config);
        let any: AnyTransport = mstp.into();
        assert_eq!(any.local_mac(), &[42]);
        assert!(any.supports_local_nonrouter_number_controls());
        assert!(any.bip_port().is_none());
    }

    #[test]
    fn any_transport_mstp_max_apdu() {
        let (serial, _) = LoopbackSerial::pair();
        let mstp = MstpTransport::new(serial, MstpConfig::default());
        let any: AnyTransport = mstp.into();
        assert_eq!(any.egress_apdu_limit(), 480);
        assert_eq!(any.local_receive_apdu_capacity(), 480);
    }

    /// The NPDU limits a router reads come through the wrapper: MS/TP's
    /// 501 octets without extended frames, and 1497 once a router has
    /// prepared it (#1665); B/IP's 1497 both ways.
    #[test]
    fn any_transport_reports_its_variants_npdu_limits() {
        use bacnet_npdu::NpduLimits;
        let (serial, _) = LoopbackSerial::pair();
        let mstp = MstpTransport::new(serial, MstpConfig::default());
        let mut any: AnyTransport = mstp.into();
        assert_eq!(any.max_npdu(), NpduLimits::both(501));
        any.prepare_for_routing();
        assert_eq!(any.max_npdu(), NpduLimits::both(1497));
        // Neither limit changes once started (#1696).
        assert!(any.max_npdu_changes().is_none());
        let bip = BipTransport::new(Ipv4Addr::LOCALHOST, 47808, Ipv4Addr::BROADCAST);
        let any: AnyTransport = bip.into();
        assert_eq!(any.max_npdu(), NpduLimits::STANDARD);
        assert!(any.max_npdu_changes().is_none());
    }

    #[test]
    fn any_transport_from_bip() {
        let bip = BipTransport::new(Ipv4Addr::LOCALHOST, 47808, Ipv4Addr::BROADCAST);
        let any: AnyTransport = bip.into();
        assert_eq!(any.egress_apdu_limit(), 1476);
        assert_eq!(any.local_receive_apdu_capacity(), 1476);
    }

    /// `as_bip` refuses `any`, naming `link` as the data link it carries.
    fn assert_refused(any: &AnyTransport, link: DataLink) {
        assert_eq!(any.data_link(), Some(link));
        assert!(matches!(
            any.as_bip(),
            Err(Error::UnsupportedTransport { required: DataLink::Bip, actual }) if actual == link
        ));
    }

    #[test]
    fn as_bip_lends_the_bip_variant_and_names_every_other_data_link() {
        let bip = BipTransport::new(Ipv4Addr::LOCALHOST, 47808, Ipv4Addr::BROADCAST);
        let any: AnyTransport = bip.into();
        assert_eq!(any.data_link(), Some(DataLink::Bip));
        let lent = any.as_bip().expect("the Bip variant lends its transport");
        assert_eq!(lent.local_mac(), any.local_mac());

        let (serial, _) = LoopbackSerial::pair();
        let mstp = MstpTransport::new(serial, MstpConfig::default());
        assert_refused(&mstp.into(), DataLink::Mstp);
        let (loopback, _) = LoopbackTransport::pair(vec![1], vec![2]);
        assert_refused(&loopback.into(), DataLink::Loopback);
        #[cfg(feature = "ipv6")]
        {
            let bip6 = Bip6Transport::new(std::net::Ipv6Addr::LOCALHOST, 47808, None);
            assert_refused(&bip6.into(), DataLink::Bip6);
        }
        #[cfg(all(feature = "ethernet", target_os = "linux"))]
        assert_refused(&EthernetTransport::new("lo").into(), DataLink::Ethernet);
    }

    #[cfg(feature = "sc-tls")]
    #[tokio::test]
    async fn as_bip_names_the_sc_data_link() {
        let (_hub_end, ws) = crate::sc_hub::ws_limits_test_support::initiating_pair().await;
        let any: AnyTransport = ScTransport::new(ws, [0x02; 6]).into();
        assert_refused(&any, DataLink::Sc);
        // The wrapper hands on the link's returns (#2572): SC's, and B/IP's,
        // which a foreign device's registration moves; MS/TP has none.
        assert_eq!(any.link_returns().map(|returns| *returns.borrow()), Some(0));
        let bip = BipTransport::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST);
        let returns = AnyTransport::from(bip).link_returns();
        assert_eq!(returns.map(|returns| *returns.borrow()), Some(0));
        let (serial, _) = LoopbackSerial::pair();
        let mstp: AnyTransport = MstpTransport::new(serial, MstpConfig::default()).into();
        assert!(mstp.link_returns().is_none());
    }

    #[test]
    fn any_transport_from_mstp() {
        let (serial, _) = LoopbackSerial::pair();
        let mstp = MstpTransport::new(serial, MstpConfig::default());
        let any: AnyTransport = mstp.into();
        assert_eq!(any.egress_apdu_limit(), 480);
        assert_eq!(any.local_receive_apdu_capacity(), 480);
    }

    #[cfg(feature = "ipv6")]
    #[test]
    fn any_transport_bip6_local_mac() {
        use crate::bip6::UnresolvedSend;
        let bip6 = crate::bip6::Bip6Transport::new(std::net::Ipv6Addr::LOCALHOST, 47808, None);
        let mut any: AnyTransport = AnyTransport::Bip6(bip6);
        // The MAC is the 3-octet VMAC (U.1.3), zero until the transport starts.
        assert_eq!(any.local_mac(), [0; 3]);
        assert!(any.supports_local_nonrouter_number_controls());
        // A router's B/IPv6 port queues an NPDU for an unresolved VMAC
        // instead of waiting on it, through the wrapper too.
        let AnyTransport::Bip6(bip6) = &any else {
            unreachable!("built as B/IPv6");
        };
        assert_eq!(bip6.unresolved_send(), UnresolvedSend::Wait);
        any.prepare_for_routing();
        let AnyTransport::Bip6(bip6) = &any else {
            unreachable!("built as B/IPv6");
        };
        assert_eq!(bip6.unresolved_send(), UnresolvedSend::Queue);
    }

    #[cfg(feature = "ipv6")]
    #[test]
    fn any_transport_bip6_max_apdu() {
        let bip6 = crate::bip6::Bip6Transport::new(std::net::Ipv6Addr::LOCALHOST, 47808, None);
        let any: AnyTransport = AnyTransport::Bip6(bip6);
        assert_eq!(any.egress_apdu_limit(), 1476);
        assert_eq!(any.local_receive_apdu_capacity(), 1476);
    }

    #[cfg(feature = "ipv6")]
    #[test]
    fn any_transport_from_bip6() {
        let bip6 = crate::bip6::Bip6Transport::new(std::net::Ipv6Addr::LOCALHOST, 47808, None);
        let any: AnyTransport = bip6.into();
        assert_eq!(any.egress_apdu_limit(), 1476);
        assert_eq!(any.local_receive_apdu_capacity(), 1476);
    }

    /// Both methods of a router's attached links are forwarded through the
    /// mixed transport (#3191): each variant answers as the transport it
    /// wraps does.
    #[test]
    fn attached_links_are_forwarded_through_the_wrapper() {
        let bip = BipTransport::new(Ipv4Addr::LOCALHOST, 47808, Ipv4Addr::BROADCAST);
        let (networks, links) = (
            bip.attached_networks().to_vec(),
            bip.attached_data_links().to_vec(),
        );
        let any: AnyTransport = bip.into();
        assert_eq!(any.attached_networks(), networks);
        assert_eq!(any.attached_data_links(), links);

        let (serial, _) = LoopbackSerial::pair();
        let mstp = MstpTransport::new(serial, MstpConfig::default());
        let (networks, links) = (
            mstp.attached_networks().to_vec(),
            mstp.attached_data_links().to_vec(),
        );
        let any: AnyTransport = mstp.into();
        assert_eq!(any.attached_networks(), networks);
        assert_eq!(any.attached_data_links(), links);

        let (loopback, _) = LoopbackTransport::pair(vec![1], vec![2]);
        let (networks, links) = (
            loopback.attached_networks().to_vec(),
            loopback.attached_data_links().to_vec(),
        );
        let any: AnyTransport = loopback.into();
        assert_eq!(any.attached_networks(), networks);
        assert_eq!(any.attached_data_links(), links);

        #[cfg(feature = "ipv6")]
        {
            let bip6 = crate::bip6::Bip6Transport::new(std::net::Ipv6Addr::LOCALHOST, 47808, None);
            let (networks, links) = (
                bip6.attached_networks().to_vec(),
                bip6.attached_data_links().to_vec(),
            );
            let any: AnyTransport = bip6.into();
            assert_eq!(any.attached_networks(), networks);
            assert_eq!(any.attached_data_links(), links);
        }
    }
}
