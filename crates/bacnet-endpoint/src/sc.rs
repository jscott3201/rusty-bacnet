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
use bacnet_server::server::{__endpoint_start_refused as start_refused, StartError};
use bacnet_transport::link::{LinkNode, OpenLink, ScSocketLink};
use bacnet_transport::sc::{ScReconnectConfig, ScTransport};
use bacnet_transport::sc_frame::Vmac;
use bacnet_types::MacAddr;
use bacnet_types::error::{Error, Refusal};
use bacnet_types::primitives::ObjectIdentifier;

use crate::session::{EndpointSession, SessionConfig, SessionRole};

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
pub struct ScEndpointBuilder {
    role: SessionRole,
    session: SessionConfig,
    database: Option<ObjectDatabase>,
    device_storage_path: Option<std::path::PathBuf>,
    identity: Option<crate::identity::DeviceIdentity>,
    vmac: Vmac,
    device_uuid: [u8; 16],
    heartbeat_interval_ms: u64,
    heartbeat_timeout_ms: u64,
    reconnect: Option<ScReconnectConfig>,
    source_audit_bindings: Vec<(ObjectIdentifier, MacAddr)>,
    source_audit_routed: crate::session::RoutedBindings,
}

impl ScEndpointBuilder {
    /// Creates an SC endpoint builder with identity + timing.
    ///
    /// Defaults: [`Both`](SessionRole::Both) roles, 30 s heartbeat interval,
    /// 60 s timeout, no reconnect. `vmac` must not be zero/broadcast and
    /// `device_uuid` must not be all-zero (checked at every build).
    pub fn new(vmac: Vmac, device_uuid: [u8; 16]) -> Self {
        Self {
            role: SessionRole::Both,
            session: SessionConfig::default(),
            database: None,
            device_storage_path: None,
            identity: None,
            vmac,
            device_uuid,
            heartbeat_interval_ms: 30_000,
            heartbeat_timeout_ms: 60_000,
            reconnect: None,
            source_audit_bindings: Vec::new(),
            source_audit_routed: Vec::new(),
        }
    }

    /// Bind a Device to its VMAC on the hub, for source Audit delivery to
    /// that Device (#2357); see
    /// [`EndpointSession::with_source_audit_device_binding`]. Every build
    /// refuses the broadcast and all-zero VMACs, this node's own and a
    /// repeated or non-Device identifier. Route data only: provision the recipient on
    /// the Device itself.
    pub fn source_audit_device_binding(mut self, device: ObjectIdentifier, vmac: Vmac) -> Self {
        self.source_audit_bindings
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
        self.source_audit_routed.push((device, network, mac, false));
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
        self.source_audit_routed.push((device, network, mac, true));
        self
    }

    /// Selects the composed roles (default [`Both`](SessionRole::Both)).
    pub fn role(mut self, role: SessionRole) -> Self {
        self.role = role;
        self
    }

    /// Sets the bounded queue capacity for every ingress/egress queue.
    pub fn queue_capacity(mut self, capacity: usize) -> Self {
        self.session.queue_capacity = capacity;
        self
    }

    /// Least time between the client role's confirmed requests to one
    /// destination (default 0: no pacing). See
    /// [`SessionConfig::requests`]; more than an hour fails
    /// [`build_loopback_session`](Self::build_loopback_session),
    /// `build_hub_session` and `connect_hub_session`, before any dial.
    pub fn min_request_interval_ms(mut self, ms: u64) -> Self {
        self.session.requests = self
            .session
            .requests
            .with_min_request_interval(std::time::Duration::from_millis(ms));
        self
    }

    /// Attaches the object database, which a server role's server serves.
    ///
    /// Build it from the same identity passed to
    /// [`device`](Self::device) so I-Am vs ReadProperty agree.
    pub fn database(mut self, db: ObjectDatabase) -> Self {
        self.database = Some(db);
        self
    }

    /// Keeps what peers write to the Device the session builds in the file
    /// at `path` (#2730), a relative one resolved against the current
    /// directory here; see [`EndpointSession::with_device_storage_path`].
    pub fn device_storage_path(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        let path = path.into();
        self.device_storage_path = Some(std::path::absolute(&path).unwrap_or(path));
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
        self.identity = Some(identity);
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

    fn validate(&self) -> Result<(), Error> {
        if self.vmac == [0; 6] || self.vmac == bacnet_transport::sc_frame::BROADCAST_VMAC {
            return Err(Error::invalid_config(
                "SC endpoint builder: vmac must not be zero or broadcast",
            ));
        }
        if self.device_uuid == [0; 16] {
            return Err(Error::invalid_config(
                "SC endpoint builder: device_uuid is required and must not be all zero",
            ));
        }
        if let Some(config) = &self.reconnect {
            config.validate()?;
        }
        // The session's own checks, so a bad queue capacity or pacing
        // interval fails before connect_hub_session dials.
        self.session.validate()?;
        crate::session::check_link_bindings(
            &self.source_audit_bindings,
            &self.source_audit_routed,
            &self.vmac,
        )?;
        // Heartbeat timing mirrors `ScTransport` startup validation range
        // (Annex AB.6.3, 3..300s interval, timeout > interval): validated
        // here without hub I/O so misconfiguration fails fast at composition
        // time. Duplicated (not imported) to keep the transport seam narrow.
        if !(3_000..=300_000).contains(&self.heartbeat_interval_ms) {
            return Err(Error::InvalidConfig(
                Refusal::new(
                    "SC endpoint builder: heartbeat interval must be 3000..=300000 ms, got {} ms",
                )
                .with_value(self.heartbeat_interval_ms),
            ));
        }
        if self.heartbeat_timeout_ms <= self.heartbeat_interval_ms {
            return Err(Error::InvalidConfig(
                Refusal::new(
                    "SC endpoint builder: heartbeat timeout must exceed interval, \
                     got interval={} ms timeout={} ms",
                )
                .with_values(self.heartbeat_interval_ms, self.heartbeat_timeout_ms),
            ));
        }
        Ok(())
    }

    /// Validates concrete SC configuration without hub I/O.
    ///
    /// Checks VMAC reservation, UUID presence, heartbeat range, reconnect
    /// config, source Audit bindings and the session settings (queue
    /// capacity, pacing interval). Returns [`Error::InvalidConfig`] on the
    /// first violation, before any dial.
    pub fn validate_only(&self) -> Result<(), Error> {
        self.validate()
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
        mut self,
        ws: bacnet_transport::sc::LoopbackWebSocket,
    ) -> Result<EndpointSession<ScTransport<bacnet_transport::sc::LoopbackWebSocket>>, StartError>
    {
        if let Err(error) = self.validate() {
            return Err(self.refused(error));
        }
        // This path has never checked the identity against the link, so
        // the link is told of none.
        match self.socket_link(ws).open_now(LinkNode::silent()) {
            Ok(open) => self.compose(open, std::convert::identity),
            Err(error) => Err(self.refused(error)),
        }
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
        mut self,
        ws: bacnet_transport::sc_tls::TlsWebSocket,
    ) -> Result<EndpointSession<ScTransport<bacnet_transport::sc_tls::TlsWebSocket>>, StartError>
    {
        if let Err(error) = self.validate().and_then(|()| self.check_identity()) {
            return Err(self.refused(error));
        }
        let ports = self.identity_ports();
        let node = self.link_node(&ports);
        match self.socket_link(ws).open_now(node) {
            Ok(open) => self.compose(open, std::convert::identity),
            Err(error) => Err(self.refused(error)),
        }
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
        if let Err(error) = self.validate().and_then(|()| self.check_identity()) {
            return Err(self.refused(error));
        }
        let ports = self.identity_ports();
        let node = self.link_node(&ports);
        let mut link = bacnet_transport::link::ScHubLink::new(hubs, self.vmac, self.device_uuid)
            .heartbeat(
                Duration::from_millis(self.heartbeat_interval_ms),
                Duration::from_millis(self.heartbeat_timeout_ms),
            );
        if let Some(config) = self.reconnect.take() {
            link = link.reconnect(config);
        }
        match Box::pin(bacnet_transport::link::LinkSpec::open(link, node)).await {
            Ok(open) => self.compose(open, wrap),
            Err(error) => Err(self.refused(error)),
        }
    }

    /// A composed identity must carry this builder's device UUID and, when
    /// it has an SC port, this builder's VMAC.
    #[cfg(feature = "sc-tls")]
    fn check_identity(&self) -> Result<(), Error> {
        let Some(identity) = self.identity.as_ref() else {
            return Ok(());
        };
        // Identity VMAC is the SC port MAC when an SC port is present;
        // otherwise the identity carries no VMAC and the builder VMAC wins.
        // UUID must always agree when both are present (durable-caller-owned).
        if identity.device_uuid() != [0; 16] && identity.device_uuid() != self.device_uuid {
            return Err(Error::invalid_config(
                "SC endpoint: identity device UUID must equal builder device_uuid",
            ));
        }
        let sc_macs: Vec<_> = identity
            .network_ports()
            .iter()
            .filter(|p| {
                p.network_type == bacnet_types::enums::NetworkType::VIRTUAL.to_raw()
                    && p.mac.as_slice().len() == 6
            })
            .map(|p| p.mac.as_slice().to_vec())
            .collect();
        if !sc_macs.is_empty() && !sc_macs.iter().any(|m| m.as_slice() == self.vmac) {
            return Err(Error::invalid_config(
                "SC endpoint: identity SC port VMAC must equal builder vmac",
            ));
        }
        Ok(())
    }

    /// A build refused for `error`, handing back the database (#2766).
    fn refused(&mut self, error: Error) -> StartError {
        start_refused(error, self.database.take())
    }

    /// This builder's link settings over a socket the caller connected, as
    /// the link spec that builds the transport ([`ScSocketLink`], #2928):
    /// this node's VMAC and UUID, the heartbeat timing and the reconnect
    /// configuration.
    fn socket_link<W: bacnet_transport::sc::WebSocketPort>(&mut self, ws: W) -> ScSocketLink<W> {
        let link = ScSocketLink::new(ws, self.vmac, self.device_uuid).heartbeat(
            Duration::from_millis(self.heartbeat_interval_ms),
            Duration::from_millis(self.heartbeat_timeout_ms),
        );
        match self.reconnect.take() {
            Some(config) => link.reconnect(config),
            None => link,
        }
    }

    /// The network type and MAC of each Network Port the composed identity
    /// declares, for [`link_node`](Self::link_node).
    #[cfg(feature = "sc-tls")]
    fn identity_ports(&self) -> Vec<(bacnet_types::enums::NetworkType, MacAddr)> {
        self.identity.as_ref().map_or_else(Vec::new, |identity| {
            identity
                .network_ports()
                .iter()
                .map(|port| {
                    let network_type =
                        bacnet_types::enums::NetworkType::from_raw(port.network_type);
                    (network_type, port.mac.clone())
                })
                .collect()
        })
    }

    /// What the link is told of the composed identity. [`check_identity`]
    /// has passed by now, with this builder's own refusals; the link makes
    /// the same two checks.
    ///
    /// [`check_identity`]: Self::check_identity
    #[cfg(feature = "sc-tls")]
    fn link_node<'a>(
        &self,
        ports: &'a [(bacnet_types::enums::NetworkType, MacAddr)],
    ) -> LinkNode<'a> {
        match &self.identity {
            Some(identity) => LinkNode::device(identity.instance())
                .with_device_uuid(identity.device_uuid())
                .with_port_macs(ports),
            None => LinkNode::silent(),
        }
    }

    /// Composes the session over an opened link as `wrap` wraps its
    /// transport, keeping the transport's link monitor.
    fn compose<
        W: bacnet_transport::sc::WebSocketPort,
        U: bacnet_transport::port::TransportPort + 'static,
    >(
        mut self,
        open: OpenLink<ScTransport<W>>,
        wrap: impl FnOnce(ScTransport<W>) -> U,
    ) -> Result<EndpointSession<U>, StartError> {
        let link = open.handles.sc;
        // `validate` checked the session settings before any dial.
        let mut endpoint =
            match EndpointSession::new(wrap(open.transport), self.role, self.session.clone()) {
                Ok(endpoint) => endpoint,
                Err(error) => return Err(self.refused(error)),
            };
        endpoint.sc_link = link;
        if let Some(db) = self.database.take() {
            endpoint = endpoint.with_database(db);
        }
        if let Some(path) = self.device_storage_path.take() {
            endpoint = endpoint.with_device_storage_path(path);
        }
        if let Some(id) = self.identity.take() {
            endpoint = endpoint.device(id);
        }
        Ok(endpoint.with_source_audit_device_bindings(
            std::mem::take(&mut self.source_audit_bindings),
            std::mem::take(&mut self.source_audit_routed),
        ))
    }
}
