//! Concrete BACnet/SC controls at endpoint level (no generic-trait erasure).
//!
//! Exposes [`ScTransport`] builders + hub handles first-class on the endpoint
//! composition. Loopback composition stays for unit validation.
#![cfg_attr(
    feature = "sc-tls",
    doc = "With `sc-tls`, [`ScEndpointBuilder::build_hub_session`] composes a session
over a [`TlsWebSocket`](bacnet_transport::sc_tls::TlsWebSocket) connected to a
local constrained-TLS [`ScHub`](bacnet_transport::sc_hub::ScHub) for RB-16 proofs."
)]
#![cfg_attr(
    not(feature = "sc-tls"),
    doc = "With `sc-tls`, `ScEndpointBuilder::build_hub_session` composes a session
over a `TlsWebSocket` connected to a local constrained-TLS `ScHub` for RB-16 proofs."
)]
//! MS/TP/Ethernet/IPv6 surfaces are out of scope.
//!
//! # Evidence level
//!
//! Real hub-relayed traffic over constrained TLS 1.3 with mutual auth is
//! proven (RB-16): hub relay preserves the originating VMAC with
//! verified-relayed-origin provenance, VMAC+UUID survive reconnect via
//! caller-owned config, and I-Am matches Device ReadProperty. Loopback
//! composition is unit validation only, never instead of the hub proof. There
//! is deliberately no BIPv6/Ethernet builder here: those data links are
//! explicitly unsupported at endpoint level (see the crate root matrix).
//!
//! # UUID ownership
//!
//! The builder neither generates nor stores the device UUID beyond the
//! caller-supplied bytes. Provision 16 bytes durably (Annex AB.1.5.3) and
//! reuse them for the device lifetime; all-zero is rejected before any hub
//! I/O.

use std::time::Duration;

use bacnet_objects::database::ObjectDatabase;
use bacnet_server::server::StartError;
#[cfg(test)]
use bacnet_transport::link::LinkNode;
#[cfg(feature = "sc-tls")]
use bacnet_transport::link::LinkSpec;
use bacnet_transport::link::ScSocketLink;
use bacnet_transport::sc::{ScReconnectConfig, ScTransport};
use bacnet_transport::sc_frame::Vmac;
use bacnet_types::MacAddr;
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;

#[cfg(test)]
use crate::session::SessionConfig;
use crate::session::{EndpointSession, NodeBuilder, NodeSettings, SessionRole};

/// Concrete SC endpoint builder (Loopback WebSocket for unit composition).
///
/// Real hub dialing previously lived only in `bacnet-client` /
/// `bacnet-server` SC builders; RB-16 adds the hub-dial path here
#[cfg_attr(
    feature = "sc-tls",
    doc = "([`build_hub_session`](Self::build_hub_session), requires `sc-tls`) so the"
)]
#[cfg_attr(
    not(feature = "sc-tls"),
    doc = "(`build_hub_session`, requires `sc-tls`) so the"
)]
/// endpoint composition owns the same concrete validation (VMAC reservation,
/// UUID presence, heartbeat timing, reconnect) without hiding behind
/// `impl TransportPort`.
///
/// ```
/// use bacnet_endpoint::sc::ScEndpointBuilder;
///
/// assert!(ScEndpointBuilder::new([0x02; 6], [0x11; 16]).validate_only().is_ok());
/// assert!(ScEndpointBuilder::new([0; 6], [0x11; 16]).validate_only().is_err());
/// ```
///
/// It forwards to [`NodeBuilder`] over an [`ScSocketLink`] or an
/// `ScHubLink` and goes once its callers have moved there (#2617).
pub struct ScEndpointBuilder {
    /// The node's settings, as [`NodeBuilder`] takes them (#2617), with
    /// the session's role. The link is made at the build, which is given
    /// the socket or the hubs.
    settings: Box<NodeSettings>,
    vmac: Vmac,
    device_uuid: [u8; 16],
    heartbeat_interval_ms: u64,
    heartbeat_timeout_ms: u64,
    reconnect: Option<ScReconnectConfig>,
}

impl ScEndpointBuilder {
    /// Creates an SC endpoint builder with identity + timing.
    ///
    /// Defaults: [`Both`](SessionRole::Both) roles, 30 s heartbeat interval,
    /// 60 s timeout, no reconnect. `vmac` must not be zero/broadcast and
    /// `device_uuid` must not be all-zero (checked at every build).
    pub fn new(vmac: Vmac, device_uuid: [u8; 16]) -> Self {
        Self {
            settings: Box::new(NodeSettings::legacy(SessionRole::Both)),
            vmac,
            device_uuid,
            heartbeat_interval_ms: 30_000,
            heartbeat_timeout_ms: 60_000,
            reconnect: None,
        }
    }

    /// Bind a Device to its VMAC on the hub, for source Audit delivery to
    /// that Device (#2357); see
    /// [`EndpointSession::with_source_audit_device_binding`]. Every build
    /// refuses the broadcast and all-zero VMACs, this node's own and a
    /// repeated or non-Device identifier. Route data only: provision the recipient on
    /// the Device itself.
    pub fn source_audit_device_binding(mut self, device: ObjectIdentifier, vmac: Vmac) -> Self {
        self.settings
            .bindings
            .push((device, MacAddr::from_slice(&vmac)));
        self
    }

    /// Bind a Device behind a router, on `network` at `mac` there, for
    /// source Audit delivery to that Device (#2371); see
    /// [`EndpointSession::with_source_audit_routed_device_binding`]. Every
    /// build refuses network 0 or 65535, an empty MAC or one past 18 octets,
    /// and a repeated or non-Device identifier. Route data only: provision
    /// the recipient on the Device itself.
    pub fn source_audit_routed_device_binding(
        mut self,
        device: ObjectIdentifier,
        network: u16,
        mac: MacAddr,
    ) -> Self {
        self.settings.routed.push((device, network, mac, false));
        self
    }

    /// [`source_audit_routed_device_binding`](Self::source_audit_routed_device_binding)
    /// with the address marked one station (#2738); see
    /// [`EndpointSession::with_source_audit_routed_one_station_binding`].
    pub fn source_audit_routed_one_station_binding(
        mut self,
        device: ObjectIdentifier,
        network: u16,
        mac: MacAddr,
    ) -> Self {
        self.settings.routed.push((device, network, mac, true));
        self
    }

    /// Selects the composed roles (default [`Both`](SessionRole::Both)).
    pub fn role(mut self, role: SessionRole) -> Self {
        self.settings.legacy_role = Some(role);
        self
    }

    /// Sets the bounded queue capacity for every ingress/egress queue.
    pub fn queue_capacity(mut self, capacity: usize) -> Self {
        self.settings.queue_capacity = capacity;
        self
    }

    /// Least time between the client role's confirmed requests to one
    /// destination (default 0: no pacing). See
    /// [`SessionConfig::requests`](crate::session::SessionConfig::requests); more than an hour fails
    /// [`build_loopback_session`](Self::build_loopback_session),
    /// `build_hub_session` and `connect_hub_session`, before any dial.
    pub fn min_request_interval_ms(mut self, ms: u64) -> Self {
        self.settings.requests = self
            .settings
            .requests
            .with_min_request_interval(std::time::Duration::from_millis(ms));
        self
    }

    /// Attaches the object database, which a server role's server serves.
    ///
    /// Build it from the same identity passed to
    /// [`device`](Self::device) so I-Am vs ReadProperty agree.
    pub fn database(mut self, db: ObjectDatabase) -> Self {
        self.settings.database = Some(db);
        self
    }

    /// Keeps what peers write to the Device the session builds in the file
    /// at `path` (#2730), a relative one resolved against the current
    /// directory here; see [`EndpointSession::with_device_storage_path`].
    pub fn device_storage_path(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.settings.set_device_storage_path(path.into());
        self
    }

    /// Composes the single Device identity (overrides SessionConfig 480).
    ///
    /// The identity VMAC + UUID must equal this builder's `vmac` +
    /// `device_uuid` (checked at hub-dial build time). At start, the requested
    /// ceiling resolves against the stable local receive capacity. An omitted
    /// database generates a Device from the resolved identity; a supplied
    /// database is preserved and its selected Device must match. The builder
    /// uses the caller-supplied UUID and does not generate or persist one.
    pub fn device(mut self, identity: crate::identity::DeviceIdentity) -> Self {
        self.settings.identity = Some(identity);
        self
    }

    /// Sets heartbeat interval/timeout (ms).
    ///
    /// Validated without hub I/O: interval must be 3_000..=300_000 and the
    /// timeout must exceed it (Annex AB.6.3 range, mirrored from
    /// `ScTransport` startup validation).
    pub fn heartbeat(mut self, interval_ms: u64, timeout_ms: u64) -> Self {
        self.heartbeat_interval_ms = interval_ms;
        self.heartbeat_timeout_ms = timeout_ms;
        self
    }

    /// Enables reconnect with the given concrete config.
    ///
    /// Validated without hub I/O; VMAC+UUID survive reconnect via this
    /// caller-owned config.
    pub fn reconnect(mut self, config: ScReconnectConfig) -> Self {
        self.reconnect = Some(config);
        self
    }

    /// Validates concrete SC configuration without hub I/O.
    ///
    /// Checks VMAC reservation, UUID presence, heartbeat range, reconnect
    /// config, source Audit bindings, the session settings (queue
    /// capacity, pacing interval) and a composed identity against the
    /// builder's UUID and VMAC (#2852), as every build does. Returns
    /// [`Error::InvalidConfig`] on the first violation, before any dial.
    pub fn validate_only(&self) -> Result<(), Error> {
        // Any socket: the checks read only the link's settings.
        let link = self.link_over(bacnet_transport::sc::LoopbackWebSocket::pair().0);
        self.settings
            .check(&link, None, || self.check_identity().map(drop))
            .map(drop)
    }

    /// Builds an unstarted Loopback-SC session for unit composition.
    ///
    /// Uses [`LoopbackWebSocket`](bacnet_transport::sc::LoopbackWebSocket):
    /// no TLS, no hub dial; the caller drives the hub side for handshake in
    /// unit proofs. RB-15 tests prefer [`LoopbackTransport`](bacnet_transport::loopback::LoopbackTransport)
    /// for full session I/O and use this builder for config validation only.
    ///
    /// A refusal, any of [`validate_only`](Self::validate_only)'s, hands
    /// back the database [`database`](Self::database) gave, as given
    /// ([`StartError`], #2766).
    pub fn build_loopback_session(
        self,
        ws: bacnet_transport::sc::LoopbackWebSocket,
    ) -> Result<EndpointSession<ScTransport<bacnet_transport::sc::LoopbackWebSocket>>, StartError>
    {
        self.build_over(ws, std::convert::identity)
    }

    /// Builds an unstarted real-hub SC session over constrained TLS (RB-16).
    ///
    /// NEW in RB-16: `ScEndpointBuilder` previously offered loopback only.
    /// The caller dials first (`TlsWebSocket::connect(url, node_tls).await`)
    /// against a local constrained-TLS [`ScHub`](bacnet_transport::sc_hub::ScHub)
    /// (the proofs take their CA from `bacnet-test-pki`); this constructor
    /// validates VMAC/UUID/heartbeat/reconnect identically to the loopback
    /// path, then composes the session
    /// above the connected socket. Identity VMAC+UUID must match the builder
    /// when an identity is composed; the device UUID stays durable-caller-owned
    /// (neither generated nor stored here). One SC node connection per session;
    /// kill/reconnect preserves VMAC+UUID via the caller-owned reconnect
    /// config (vs transient connections that renegotiate).
    ///
    /// The transport has no way to dial a fresh connection, so
    /// [`reconnect`](Self::reconnect) can only reuse this socket.
    /// [`connect_hub_session`](Self::connect_hub_session) dials the hub
    /// itself and redials it, and a failover hub, after a loss.
    ///
    /// A refusal hands back the database [`database`](Self::database)
    /// gave, as given ([`StartError`], #2766).
    #[cfg(feature = "sc-tls")]
    #[cfg_attr(docsrs, doc(cfg(feature = "sc-tls")))]
    pub fn build_hub_session(
        self,
        ws: bacnet_transport::sc_tls::TlsWebSocket,
    ) -> Result<EndpointSession<ScTransport<bacnet_transport::sc_tls::TlsWebSocket>>, StartError>
    {
        self.build_over(ws, std::convert::identity)
    }

    /// Dials the hubs `hubs` names and builds an unstarted session over the
    /// connection, as [`BACnetClient::sc_builder`](bacnet_client::client::BACnetClient::sc_builder)
    /// does for a client (#1946).
    ///
    /// Everything is checked before any dial: this builder's settings (those
    /// of [`validate_only`](Self::validate_only)), the composed identity as in
    /// [`build_hub_session`](Self::build_hub_session), and the hub settings
    /// [`ScHubDialer::connect`](bacnet_transport::sc::ScHubDialer::connect)
    /// checks, with this builder's [`reconnect`](Self::reconnect)
    /// configuration, which a failover hub needs. With it, the transport redials a lost hub and
    /// moves between the primary and failover hubs as the client's does;
    /// follow it through [`EndpointSession::sc_link`]. A refusal, a dial
    /// that fails included, hands back the database
    /// [`database`](Self::database) gave, as given ([`StartError`], #2766).
    ///
    /// ```no_run
    /// use bacnet_endpoint::sc::ScEndpointBuilder;
    /// use bacnet_transport::sc::{ScEvent, ScHubDialer, ScReconnectConfig};
    /// use bacnet_transport::sc_tls::ScNodeTlsConfig;
    ///
    /// async fn run(tls: ScNodeTlsConfig) -> Result<(), bacnet_types::error::Error> {
    ///     let hubs = ScHubDialer::new("wss://hub.example.com/bacnet", tls)
    ///         .failover_url("wss://failover.example.com/bacnet");
    ///     let mut session = ScEndpointBuilder::new([0x02, 0, 0, 0, 0, 0x01], [0x42; 16])
    ///         .reconnect(ScReconnectConfig::default())
    ///         .connect_hub_session(hubs)
    ///         .await?;
    ///     let link = session.sc_link().expect("an SC session");
    ///     // Subscribed before start, so it holds the first connection.
    ///     let mut events = link.connection_events();
    ///     session.start().await?;
    ///     assert!(matches!(events.recv().await, Ok(ScEvent::Connected { .. })));
    ///     let _status = link.connection_status();
    ///     session.stop().await?;
    ///     Ok(())
    /// }
    /// ```
    #[cfg(feature = "sc-tls")]
    #[cfg_attr(docsrs, doc(cfg(feature = "sc-tls")))]
    pub async fn connect_hub_session(
        self,
        hubs: bacnet_transport::sc::ScHubDialer,
    ) -> Result<EndpointSession<ScTransport<bacnet_transport::sc_tls::TlsWebSocket>>, StartError>
    {
        self.connect_hub_session_wrapped(hubs, std::convert::identity)
            .await
    }

    /// Dials and builds the session [`connect_hub_session`](Self::connect_hub_session)
    /// would, with its one SC transport passed through `wrap` first (#2617),
    /// as [`BipEndpointBuilder::build_session_wrapped`](crate::bip::BipEndpointBuilder::build_session_wrapped)
    /// does. The transport's link monitor is taken before `wrap`, so
    /// [`EndpointSession::sc_link`] keeps working. `wrap` must pass every
    /// [`TransportPort`](bacnet_transport::port::TransportPort) call through
    /// to the transport it is given.
    #[cfg(feature = "sc-tls")]
    #[cfg_attr(docsrs, doc(cfg(feature = "sc-tls")))]
    pub async fn connect_hub_session_wrapped<U: bacnet_transport::port::TransportPort + 'static>(
        mut self,
        hubs: bacnet_transport::sc::ScHubDialer,
        wrap: impl FnOnce(ScTransport<bacnet_transport::sc_tls::TlsWebSocket>) -> U,
    ) -> Result<EndpointSession<U>, StartError> {
        let mut link = bacnet_transport::link::ScHubLink::new(hubs, self.vmac, self.device_uuid)
            .heartbeat(
                Duration::from_millis(self.heartbeat_interval_ms),
                Duration::from_millis(self.heartbeat_timeout_ms),
            );
        if let Some(config) = self.reconnect.take() {
            link = link.reconnect(config);
        }
        let (vmac, device_uuid) = (self.vmac, self.device_uuid);
        let (link, _server, prepared) = NodeBuilder::with_settings(link, self.settings)
            .prepare_with(|settings| identity_ports(settings, vmac, device_uuid).map(drop))?;
        let opening = link.open(prepared.link_node());
        match Box::pin(opening).await {
            Ok(open) => {
                let (transport, handles) = crate::session::open_parts(open);
                prepared.finish(wrap(transport), handles, None)
            }
            Err(error) => Err(prepared.refused(error)),
        }
    }

    /// A composed identity must carry this builder's device UUID and this
    /// builder's VMAC on every BACnet/SC port it declares (#2852). Gives
    /// those ports' MACs, which the link is told
    /// (`link_node`) and checks again. The session's
    /// start makes the VMAC check once more, for an identity given to the
    /// session after the build.
    fn check_identity(&self) -> Result<Vec<MacAddr>, Error> {
        identity_ports(&self.settings, self.vmac, self.device_uuid)
    }

    /// This builder's link settings over a socket, as the link spec that
    /// builds the transport ([`ScSocketLink`], #2928): this node's VMAC and
    /// UUID, the heartbeat timing and the reconnect configuration.
    fn link_over<W: bacnet_transport::sc::WebSocketPort>(&self, ws: W) -> ScSocketLink<W> {
        let link = ScSocketLink::new(ws, self.vmac, self.device_uuid).heartbeat(
            Duration::from_millis(self.heartbeat_interval_ms),
            Duration::from_millis(self.heartbeat_timeout_ms),
        );
        match &self.reconnect {
            Some(config) => link.reconnect(config.clone()),
            None => link,
        }
    }

    /// What the link is told of the composed identity: its UUID and the
    /// MACs of its BACnet/SC ports, which [`check_identity`] gave once it
    /// passed, with this builder's own refusals; the link makes the same
    /// two checks.
    ///
    /// [`check_identity`]: Self::check_identity
    #[cfg(test)]
    fn link_node<'a>(&self, sc_ports: &'a [MacAddr]) -> LinkNode<'a> {
        match &self.settings.identity {
            Some(identity) => LinkNode::device(identity.instance())
                .with_device_uuid(identity.device_uuid())
                .with_sc_port_macs(sc_ports),
            None => LinkNode::silent(),
        }
    }

    /// Builds the session over the socket `ws`, which the caller connected,
    /// with its one SC transport passed through `wrap`.
    fn build_over<W: bacnet_transport::sc::WebSocketPort, U>(
        self,
        ws: W,
        wrap: impl FnOnce(ScTransport<W>) -> U,
    ) -> Result<EndpointSession<U>, StartError>
    where
        U: bacnet_transport::port::TransportPort + 'static,
    {
        let link = self.link_over(ws);
        let (vmac, device_uuid) = (self.vmac, self.device_uuid);
        let (link, _server, prepared) = NodeBuilder::with_settings(link, self.settings)
            .prepare_with(|settings| identity_ports(settings, vmac, device_uuid).map(drop))?;
        match link.open_now(prepared.link_node()) {
            Ok(open) => {
                let (transport, handles) = crate::session::open_parts(open);
                prepared.finish(wrap(transport), handles, None)
            }
            Err(error) => Err(prepared.refused(error)),
        }
    }
}

/// The SC endpoint builder's own wording of the identity rule (#2852), which
/// [`NodeBuilder`]'s checks make again in the link's words: the identity of
/// `settings` must carry `device_uuid`, and `vmac` on every BACnet/SC port
/// it declares. Gives those ports' MACs.
fn identity_ports(
    settings: &NodeSettings,
    vmac: Vmac,
    device_uuid: [u8; 16],
) -> Result<Vec<MacAddr>, Error> {
    let Some(identity) = settings.identity.as_ref() else {
        return Ok(Vec::new());
    };
    // UUID must always agree when both are present (durable-caller-owned).
    if identity.device_uuid() != [0; 16] && identity.device_uuid() != device_uuid {
        return Err(Error::invalid_config(
            "SC endpoint: identity device UUID must equal builder device_uuid",
        ));
    }
    let ports = identity.network_ports();
    bacnet_objects::device_identity::check_sc_link_ports(ports, Some(&vmac))?;
    Ok(bacnet_objects::device_identity::sc_link_ports(ports)?
        .map(|port| port.mac.clone())
        .collect())
}

#[cfg(test)]
#[path = "sc_identity_tests.rs"]
mod identity_tests;
