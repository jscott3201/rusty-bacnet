//! [`ScSocketLink`] and `ScHubLink`: the BACnet/SC link specs.

use std::time::Duration;

use bacnet_types::MacAddr;
use bacnet_types::enums::NetworkType;
use bacnet_types::error::Error;

use super::{LinkHandles, LinkNode, LinkSpec, OpenLink};
use crate::sc::{ScReconnectConfig, ScTransport, WebSocketPort};
use crate::sc_frame::{BROADCAST_VMAC, UNKNOWN_VMAC, Vmac};

/// What both SC links hold: the node's VMAC and device UUID, the heartbeat
/// timing and the reconnect configuration.
#[derive(Clone)]
struct ScSettings {
    vmac: Vmac,
    device_uuid: [u8; 16],
    heartbeat_interval: Duration,
    heartbeat_timeout: Duration,
    reconnect: Option<ScReconnectConfig>,
}

impl ScSettings {
    fn new(vmac: Vmac, device_uuid: [u8; 16]) -> Self {
        Self {
            vmac,
            device_uuid,
            heartbeat_interval: Duration::from_secs(30),
            heartbeat_timeout: Duration::from_secs(60),
            reconnect: None,
        }
    }

    /// The link's own checks, then its agreement with the node's identity.
    fn check(&self, node: LinkNode<'_>) -> Result<(), Error> {
        if self.vmac == UNKNOWN_VMAC || self.vmac == BROADCAST_VMAC {
            return Err(Error::invalid_config(
                "BACnet/SC link: the VMAC must not be zero or broadcast",
            ));
        }
        if self.device_uuid == [0; 16] {
            return Err(Error::invalid_config(
                "BACnet/SC link: the device UUID must not be all zero",
            ));
        }
        if let Some(config) = &self.reconnect {
            config.validate()?;
        }
        let (interval_ms, timeout_ms) = self.heartbeat_ms()?;
        // The transport's own range check, the one its start makes.
        crate::sc::heartbeat::validate_heartbeat_timing_ms(interval_ms, timeout_ms)?;
        self.check_node(node)
    }

    /// The heartbeat timing in the milliseconds the transport takes. A
    /// fraction of a millisecond is refused, not rounded.
    fn heartbeat_ms(&self) -> Result<(u64, u64), Error> {
        let whole = |time: Duration| {
            time.subsec_nanos()
                .is_multiple_of(1_000_000)
                .then(|| u64::try_from(time.as_millis()).unwrap_or(u64::MAX))
        };
        match (
            whole(self.heartbeat_interval),
            whole(self.heartbeat_timeout),
        ) {
            (Some(interval), Some(timeout)) => Ok((interval, timeout)),
            _ => Err(Error::invalid_config(
                "BACnet/SC link: heartbeat timing must be whole milliseconds",
            )),
        }
    }

    /// A node's identity must carry this link's device UUID when it states
    /// one, and this link's VMAC when it declares BACnet/SC ports.
    fn check_node(&self, node: LinkNode<'_>) -> Result<(), Error> {
        if node
            .device_uuid()
            .is_some_and(|uuid| uuid != self.device_uuid)
        {
            return Err(Error::invalid_config(
                "BACnet/SC link: the identity's device UUID must equal the link's",
            ));
        }
        let mut sc_ports = node
            .port_macs()
            .iter()
            .filter(|(network_type, mac)| {
                *network_type == NetworkType::VIRTUAL && mac.len() == self.vmac.len()
            })
            .map(|(_, mac)| mac.as_slice())
            .peekable();
        if sc_ports.peek().is_some() && !sc_ports.any(|mac| mac == self.vmac) {
            return Err(Error::invalid_config(
                "BACnet/SC link: the identity's BACnet/SC port VMAC must equal the link's",
            ));
        }
        Ok(())
    }

    /// Give `transport` the UUID and heartbeat timing, and the reconnect
    /// configuration when this link still holds it, and take its handles.
    fn finish<W: WebSocketPort>(
        self,
        transport: ScTransport<W>,
    ) -> Result<OpenLink<ScTransport<W>>, Error> {
        let (interval_ms, timeout_ms) = self.heartbeat_ms()?;
        let mut transport = transport
            .with_device_uuid(self.device_uuid)
            .with_heartbeat_interval_ms(interval_ms)
            .with_heartbeat_timeout_ms(timeout_ms);
        if let Some(config) = self.reconnect {
            transport = transport.with_reconnect(config);
        }
        let handles = LinkHandles {
            sc: Some(transport.link_monitor()),
            frame_tap: Some(transport.frame_tap().clone()),
            ..LinkHandles::default()
        };
        Ok(OpenLink::new(transport, handles))
    }
}

/// A BACnet/SC link over a WebSocket the caller connected: the loopback
/// socket of a test, or a TLS socket dialed by hand.
///
/// The transport cannot dial again, so [`reconnect`](Self::reconnect) can
/// only reuse this socket; `ScHubLink` dials the hub itself.
///
/// ```
/// use bacnet_transport::link::{LinkNode, LinkSpec, ScSocketLink};
/// use bacnet_transport::sc::LoopbackWebSocket;
///
/// let (socket, _hub_side) = LoopbackWebSocket::pair();
/// let link = ScSocketLink::new(socket, [0x02, 0, 0, 0, 0, 0x01], [0x42; 16]);
/// // An identity that states another UUID is refused.
/// assert!(link.validate(LinkNode::device(7).with_device_uuid([0x43; 16])).is_err());
/// assert!(link.open_now(LinkNode::silent())?.handles.sc.is_some());
/// # Ok::<(), bacnet_types::error::Error>(())
/// ```
#[must_use = "a link spec does nothing until it is opened"]
pub struct ScSocketLink<W: WebSocketPort> {
    socket: W,
    settings: ScSettings,
}

impl<W: WebSocketPort> ScSocketLink<W> {
    /// A BACnet/SC link over `socket` for the node `vmac` with
    /// `device_uuid`. The heartbeat is sent every 30 s and times out after
    /// 60 s; there is no reconnect.
    pub fn new(socket: W, vmac: Vmac, device_uuid: [u8; 16]) -> Self {
        Self {
            socket,
            settings: ScSettings::new(vmac, device_uuid),
        }
    }

    /// The heartbeat interval and the timeout after which the connection
    /// counts as lost: whole milliseconds, the interval within the range
    /// Annex AB.6.3 allows and the timeout longer than it.
    pub fn heartbeat(mut self, interval: Duration, timeout: Duration) -> Self {
        self.settings.heartbeat_interval = interval;
        self.settings.heartbeat_timeout = timeout;
        self
    }

    /// Reconnect after a loss as `config` says. See
    /// [`ScTransport::with_reconnect`].
    pub fn reconnect(mut self, config: ScReconnectConfig) -> Self {
        self.settings.reconnect = Some(config);
        self
    }

    /// Open the link without waiting: the unstarted transport over the
    /// socket, with its link monitor and frame tap.
    ///
    /// # Errors
    ///
    /// What [`validate`](LinkSpec::validate) refuses.
    pub fn open_now(self, node: LinkNode<'_>) -> Result<OpenLink<ScTransport<W>>, Error> {
        self.settings.check(node)?;
        let transport = ScTransport::new(self.socket, self.settings.vmac);
        self.settings.finish(transport)
    }
}

impl<W: WebSocketPort> LinkSpec for ScSocketLink<W> {
    type Transport = ScTransport<W>;
    type Peer = Vmac;

    fn validate(&self, node: LinkNode<'_>) -> Result<(), Error> {
        self.settings.check(node)
    }

    fn open(
        self,
        node: LinkNode<'_>,
    ) -> impl Future<Output = Result<OpenLink<ScTransport<W>>, Error>> + Send {
        std::future::ready(self.open_now(node))
    }

    /// This node's VMAC: a binding may not name it.
    fn binding_reference(&self) -> Option<Vmac> {
        Some(self.settings.vmac)
    }

    fn peer_mac(peer: &Vmac) -> MacAddr {
        MacAddr::from_slice(peer)
    }
}

#[cfg(feature = "sc-tls")]
pub use hub::ScHubLink;

#[cfg(feature = "sc-tls")]
mod hub {
    use super::*;
    use crate::sc::ScHubDialer;
    use crate::sc_tls::TlsWebSocket;

    /// A BACnet/SC link that dials its hub: the one link whose
    /// [`open`](LinkSpec::open) touches the network, so it has no
    /// `open_now`.
    ///
    /// The hub URLs, the TLS configuration and the connect timeout are the
    /// [`ScHubDialer`]'s, passed through to it unchanged. With
    /// [`reconnect`](Self::reconnect) the transport redials a lost hub, and
    /// a failover hub needs it.
    ///
    /// ```no_run
    /// use bacnet_transport::link::{LinkNode, LinkSpec, ScHubLink};
    /// use bacnet_transport::sc::{ScHubDialer, ScReconnectConfig};
    /// use bacnet_transport::sc_tls::ScNodeTlsConfig;
    ///
    /// async fn run(tls: ScNodeTlsConfig) -> Result<(), bacnet_types::error::Error> {
    ///     let hubs = ScHubDialer::new("wss://hub.example.com/bacnet", tls);
    ///     let link = ScHubLink::new(hubs, [0x02, 0, 0, 0, 0, 0x01], [0x42; 16])
    ///         .reconnect(ScReconnectConfig::default());
    ///     // Nothing is dialed until every check has passed.
    ///     link.validate(LinkNode::silent())?;
    ///     let open = link.open(LinkNode::silent()).await?;
    ///     let _events = open.handles.sc.expect("an SC link").connection_events();
    ///     Ok(())
    /// }
    /// ```
    #[must_use = "a link spec does nothing until it is opened"]
    pub struct ScHubLink {
        hubs: ScHubDialer,
        settings: ScSettings,
    }

    impl ScHubLink {
        /// A BACnet/SC link to the hubs `hubs` names, for the node `vmac`
        /// with `device_uuid`. The heartbeat is sent every 30 s and times
        /// out after 60 s; there is no reconnect.
        pub fn new(hubs: ScHubDialer, vmac: Vmac, device_uuid: [u8; 16]) -> Self {
            Self {
                hubs,
                settings: ScSettings::new(vmac, device_uuid),
            }
        }

        /// The heartbeat interval and the timeout after which the
        /// connection counts as lost: whole milliseconds, the interval
        /// within the range Annex AB.6.3 allows and the timeout longer
        /// than it.
        pub fn heartbeat(mut self, interval: Duration, timeout: Duration) -> Self {
            self.settings.heartbeat_interval = interval;
            self.settings.heartbeat_timeout = timeout;
            self
        }

        /// Redial a lost hub as `config` says, and move between the primary
        /// and failover hubs. See [`ScHubDialer::connect`].
        pub fn reconnect(mut self, config: ScReconnectConfig) -> Self {
            self.settings.reconnect = Some(config);
            self
        }

        /// This link's checks, then the dialer's own.
        fn check(&self, node: LinkNode<'_>) -> Result<(), Error> {
            self.settings.check(node)?;
            self.hubs.validate(self.settings.reconnect.as_ref())
        }
    }

    impl LinkSpec for ScHubLink {
        type Transport = ScTransport<TlsWebSocket>;
        type Peer = Vmac;

        fn validate(&self, node: LinkNode<'_>) -> Result<(), Error> {
            self.check(node)
        }

        fn open(
            self,
            node: LinkNode<'_>,
        ) -> impl Future<Output = Result<OpenLink<ScTransport<TlsWebSocket>>, Error>> + Send
        {
            // Checked here, before the future exists, so it borrows nothing
            // of the node.
            let checked = self.check(node);
            async move {
                checked?;
                let Self { hubs, mut settings } = self;
                // The dialer takes the reconnect configuration: it sets the
                // transport's redial with it.
                let reconnect = settings.reconnect.take();
                let transport = hubs.connect(settings.vmac, reconnect).await?;
                settings.finish(transport)
            }
        }

        /// This node's VMAC: a binding may not name it.
        fn binding_reference(&self) -> Option<Vmac> {
            Some(self.settings.vmac)
        }

        fn peer_mac(peer: &Vmac) -> MacAddr {
            MacAddr::from_slice(peer)
        }
    }
}
