//! [`ScSocketLink`] and `ScHubLink`: the BACnet/SC link specs.

use std::time::Duration;

use bacnet_types::MacAddr;
use bacnet_types::data_link::DataLink;
use bacnet_types::error::Error;

use super::{LinkHandles, LinkNode, LinkSpec, OpenLink};
use crate::sc::heartbeat::{DEFAULT_HEARTBEAT_INTERVAL_MS, DEFAULT_HEARTBEAT_TIMEOUT_MS};
use crate::sc::{ScNpduAdmissionPolicy, ScReconnectConfig, ScTransport, WebSocketPort};
use crate::sc_frame::{BROADCAST_VMAC, UNKNOWN_VMAC, Vmac};

/// What both SC links hold: the node's VMAC and device UUID, the heartbeat
/// timing, the disconnect wait, the reconnect configuration and the NPDU
/// admission policy.
#[derive(Clone)]
struct ScSettings {
    vmac: Vmac,
    device_uuid: [u8; 16],
    heartbeat_interval: Duration,
    heartbeat_timeout: Duration,
    disconnect_wait: Duration,
    reconnect: Option<ScReconnectConfig>,
    npdu_admission_policy: ScNpduAdmissionPolicy,
}

impl ScSettings {
    fn new(vmac: Vmac, device_uuid: [u8; 16]) -> Self {
        Self {
            vmac,
            device_uuid,
            // The transport's own defaults: 30 s and 60 s.
            heartbeat_interval: Duration::from_millis(DEFAULT_HEARTBEAT_INTERVAL_MS),
            heartbeat_timeout: Duration::from_millis(DEFAULT_HEARTBEAT_TIMEOUT_MS),
            disconnect_wait: crate::sc::CLOSE_GRACE,
            reconnect: None,
            npdu_admission_policy: ScNpduAdmissionPolicy::default(),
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
        // The policy's own check, next in the order the transport's start
        // makes them.
        self.npdu_admission_policy.validate()?;
        crate::sc::port_status::check_disconnect_wait(self.disconnect_wait)?;
        self.check_node(node)
    }

    /// The heartbeat timing in the milliseconds the transport takes. A
    /// fraction of a millisecond is refused, not rounded.
    fn heartbeat_ms(&self) -> Result<(u64, u64), Error> {
        match (
            whole_ms(self.heartbeat_interval),
            whole_ms(self.heartbeat_timeout),
        ) {
            (Some(interval), Some(timeout)) => Ok((interval, timeout)),
            _ => Err(Error::invalid_config(
                "BACnet/SC link: heartbeat timing must be whole milliseconds",
            )),
        }
    }

    /// A node's identity must carry this link's device UUID when it states
    /// one, and this link's VMAC on every BACnet/SC port it declares
    /// (#2852): a second port naming another node is refused, not passed
    /// over because the first agrees.
    fn check_node(&self, node: LinkNode<'_>) -> Result<(), Error> {
        if node
            .device_uuid()
            .is_some_and(|uuid| uuid != self.device_uuid)
        {
            return Err(Error::invalid_config(
                "BACnet/SC link: the identity's device UUID must equal the link's",
            ));
        }
        if node
            .sc_port_macs()
            .iter()
            .any(|mac| mac.as_slice() != self.vmac)
        {
            return Err(Error::invalid_config(
                "BACnet/SC link: the identity's BACnet/SC port VMAC must equal the link's",
            ));
        }
        Ok(())
    }

    /// Give `transport` the UUID, the NPDU admission policy and the
    /// heartbeat timing, and the reconnect configuration when this link
    /// still holds it, and take its handles.
    fn finish<W: WebSocketPort>(
        self,
        transport: ScTransport<W>,
    ) -> Result<OpenLink<ScTransport<W>>, Error> {
        let (interval_ms, timeout_ms) = self.heartbeat_ms()?;
        let mut transport = transport
            .with_device_uuid(self.device_uuid)
            .with_npdu_per_origin_limit(self.npdu_admission_policy.per_origin_limit)
            .with_control_rate_limit(self.npdu_admission_policy.control_rate)
            .with_heartbeat_interval_ms(interval_ms)
            .with_heartbeat_timeout_ms(timeout_ms)
            .with_disconnect_wait(self.disconnect_wait);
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

/// `time` in the milliseconds the transport takes, or `None` when it has
/// part of a millisecond.
fn whole_ms(time: Duration) -> Option<u64> {
    time.subsec_nanos()
        .is_multiple_of(1_000_000)
        .then(|| u64::try_from(time.as_millis()).unwrap_or(u64::MAX))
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
    /// `None`: the transport's default.
    connect_timeout: Option<Duration>,
}

impl<W: WebSocketPort> ScSocketLink<W> {
    /// A BACnet/SC link over `socket` for the node `vmac` with
    /// `device_uuid`. The other settings start at the transport's
    /// defaults: a heartbeat every 30 s that times out after 60 s, the
    /// default NPDU admission policy and no reconnect.
    pub fn new(socket: W, vmac: Vmac, device_uuid: [u8; 16]) -> Self {
        Self {
            socket,
            settings: ScSettings::new(vmac, device_uuid),
            connect_timeout: None,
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

    /// How long a Disconnect-Request waits for its answer before the close
    /// (default 1 s; 1 to 300 s). See [`ScTransport::with_disconnect_wait`].
    pub fn disconnect_wait(mut self, wait: Duration) -> Self {
        self.settings.disconnect_wait = wait;
        self
    }

    /// How long the connect handshake over the socket may take (default
    /// 10 s, the transport's), in whole milliseconds. See
    /// [`ScTransport::with_connect_timeout_ms`]. `ScHubLink` has no such
    /// setter: its dialer's connect timeout bounds the dial and the
    /// handshake both.
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = Some(timeout);
        self
    }

    /// Reconnect after a loss as `config` says. See
    /// [`ScTransport::with_reconnect`].
    pub fn reconnect(mut self, config: ScReconnectConfig) -> Self {
        self.settings.reconnect = Some(config);
        self
    }

    /// How many NPDUs one origin may hold in the receive queue, and the
    /// rate of network-layer messages taken from one source. See
    /// [`ScTransport::with_npdu_per_origin_limit`] and
    /// [`ScTransport::with_control_rate_limit`];
    /// [`validate`](LinkSpec::validate) makes the policy's own check.
    pub fn npdu_admission_policy(mut self, policy: ScNpduAdmissionPolicy) -> Self {
        self.settings.npdu_admission_policy = policy;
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
        let connect_timeout_ms = self.connect_timeout_ms()?;
        let mut transport = ScTransport::new(self.socket, self.settings.vmac);
        if let Some(ms) = connect_timeout_ms {
            transport = transport.with_connect_timeout_ms(ms);
        }
        self.settings.finish(transport)
    }

    /// The connect timeout in the milliseconds the transport takes, when
    /// one was set. A fraction of a millisecond is refused, not rounded.
    fn connect_timeout_ms(&self) -> Result<Option<u64>, Error> {
        match self.connect_timeout.map(whole_ms) {
            Some(None) => Err(Error::invalid_config(
                "BACnet/SC link: the connect timeout must be whole milliseconds",
            )),
            Some(ms) => Ok(ms),
            None => Ok(None),
        }
    }
}

impl<W: WebSocketPort> super::Sealed for ScSocketLink<W> {}

impl<W: WebSocketPort> LinkSpec for ScSocketLink<W> {
    type Transport = ScTransport<W>;
    type Peer = Vmac;

    fn validate(&self, node: LinkNode<'_>) -> Result<(), Error> {
        self.settings.check(node)?;
        self.connect_timeout_ms().map(drop)
    }

    fn open(
        self,
        node: LinkNode<'_>,
    ) -> impl Future<Output = Result<OpenLink<ScTransport<W>>, Error>> + Send + use<W> {
        std::future::ready(self.open_now(node))
    }

    /// This node's VMAC: a binding may not name it.
    fn binding_reference(&self) -> Option<Vmac> {
        Some(self.settings.vmac)
    }

    fn data_link(&self) -> Option<DataLink> {
        Some(DataLink::Sc)
    }

    fn peer_mac(peer: &Vmac) -> MacAddr {
        MacAddr::from_slice(peer)
    }
}

#[cfg(feature = "sc-tls")]
pub use hub::ScHubLink;

#[cfg(feature = "sc-tls")]
mod hub {
    use bacnet_types::sc_port::{
        ScPortBeforeDial, ScPortCertificatePems, ScPortChanges, ScPortRefusal, ScPortSettings,
    };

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
        /// with `device_uuid`. The other settings start at the
        /// transport's defaults: a heartbeat every 30 s that times out
        /// after 60 s, the default NPDU admission policy and no reconnect.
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

        /// How long a Disconnect-Request waits for its answer before the
        /// close (default 1 s; 1 to 300 s). See
        /// [`ScTransport::with_disconnect_wait`].
        pub fn disconnect_wait(mut self, wait: Duration) -> Self {
            self.settings.disconnect_wait = wait;
            self
        }

        /// Redial a lost hub as `config` says, and move between the primary
        /// and failover hubs. See [`ScHubDialer::connect`].
        pub fn reconnect(mut self, config: ScReconnectConfig) -> Self {
            self.settings.reconnect = Some(config);
            self
        }

        /// How many NPDUs one origin may hold in the receive queue, and
        /// the rate of network-layer messages taken from one source. See
        /// [`ScTransport::with_npdu_per_origin_limit`] and
        /// [`ScTransport::with_control_rate_limit`];
        /// [`validate`](LinkSpec::validate) makes the policy's own check.
        pub fn npdu_admission_policy(mut self, policy: ScNpduAdmissionPolicy) -> Self {
            self.settings.npdu_admission_policy = policy;
            self
        }

        /// This link's checks, then the dialer's own.
        fn check(&self, node: LinkNode<'_>) -> Result<(), Error> {
            self.settings.check(node)?;
            self.hubs.validate(self.settings.reconnect.as_ref())
        }
    }

    impl crate::link::Sealed for ScHubLink {}

    impl LinkSpec for ScHubLink {
        type Transport = ScTransport<TlsWebSocket>;
        type Peer = Vmac;

        fn validate(&self, node: LinkNode<'_>) -> Result<(), Error> {
            self.check(node)
        }

        fn open(
            self,
            node: LinkNode<'_>,
        ) -> impl Future<Output = Result<OpenLink<ScTransport<TlsWebSocket>>, Error>> + Send + use<>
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

        fn data_link(&self) -> Option<DataLink> {
            Some(DataLink::Sc)
        }

        fn peer_mac(peer: &Vmac) -> MacAddr {
            MacAddr::from_slice(peer)
        }

        /// This link, whose every hub dial goes through the dialer's port
        /// configuration.
        fn sc_port(&self) -> Option<&dyn ScPortBeforeDial> {
            Some(self)
        }
    }

    impl ScPortBeforeDial for ScHubLink {
        fn settings(&self) -> ScPortSettings {
            let mut settings = ScPortSettings::default();
            self.hubs.describe(&mut settings);
            if let Some(reconnect) = &self.settings.reconnect {
                reconnect.describe(&mut settings);
            }
            settings.disconnect_wait = self.settings.disconnect_wait;
            settings.heartbeat = self.settings.heartbeat_interval;
            settings.device_uuid = self.settings.device_uuid;
            settings
        }

        fn certificates(&self) -> Result<ScPortCertificatePems, ScPortRefusal> {
            self.hubs.port_tls().certificates()
        }

        fn signing_request(&self) -> Result<Vec<u8>, ScPortRefusal> {
            (self.hubs.port_tls().before_dial(self.settings())).signing_request()
        }

        fn restore_stored(
            &self,
            stored: &ScPortChanges,
        ) -> Result<Option<ScPortRefusal>, ScPortRefusal> {
            self.hubs.port_tls().restore_stored(stored)
        }
    }
}
