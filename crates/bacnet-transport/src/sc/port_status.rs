//! What a BACnet/SC transport lends its Network Port object (#2852): the
//! settings it started with and a live view of its hub connector, through
//! [`ScPortStatus`].
//!
//! The settings are recorded once, when the transport starts; the
//! connector state and the VMAC are read from the observer, a leaf lock
//! held only for a copy, so a read under the database guard never waits on
//! the link.
//!
//! A transport built through `ScPortTls::connect` (feature `sc-tls`)
//! also lends its certificates and takes its port's changes, through that
//! configuration: it runs the stored set from before its first
//! connection, and takes changes once it also reconnects (§6.18 of the
//! design note). Its direct dials and listener go through the same
//! configuration (`with_direct_port_tls`, `DirectAcceptConfig::for_port`);
//! a connector, failover socket or failover connector of the
//! application's own, or a direct dialer or listener of another
//! configuration, unbinds it.

use std::time::Duration;

#[cfg(feature = "sc-tls")]
use bacnet_types::constructed::BACnetSCFailedConnectionRequest;
use bacnet_types::constructed::{BACnetSCDirectConnection, BACnetSCHubConnection};
use bacnet_types::enums::ScHubConnectorState;
use bacnet_types::error::Error;
use bacnet_types::sc_port::{ScActiveHub, ScPortClock, ScPortSettings, ScPortStatus};

use super::observability::ScObserver;
use super::{ScLinkMonitor, ScTransport, WebSocketPort};
use crate::sc_frame::Vmac;
#[cfg(feature = "sc-tls")]
use crate::sc_tls::BuiltWith;
#[cfg(feature = "sc-tls")]
use bacnet_types::sc_port::{
    ScPortCertificatePems, ScPortChanges, ScPortRefusal, ScPortRestore, ScPortSwap,
};
#[cfg(feature = "sc-tls")]
use bacnet_types::sync::MutexExt;

/// The shortest wait for a Disconnect-ACK a transport takes.
const MIN_DISCONNECT_WAIT: Duration = Duration::from_secs(1);
/// The longest wait for a Disconnect-ACK a transport takes.
const MAX_DISCONNECT_WAIT: Duration = Duration::from_secs(300);

impl<W: WebSocketPort> ScTransport<W> {
    /// Set how long a Disconnect-Request this node sends waits for its
    /// Disconnect-ACK before the node closes the socket (builder-style;
    /// default 1 second). It applies to the hub connection, to leaving the
    /// failover hub for the primary and to a direct connection this node
    /// ends, and its Network Port reports it. A stop's own time limit still
    /// caps the wait.
    ///
    /// [`TransportPort::start`](crate::port::TransportPort::start) refuses a
    /// wait below 1 second or above 300 seconds.
    pub fn with_disconnect_wait(mut self, wait: Duration) -> Self {
        self.disconnect_wait = wait;
        self
    }

    /// Forget the port configuration this link's hub dials went through
    /// (#2852), for a socket or dial of the application's own: the link
    /// takes none of that port's changes, and the port's activations no
    /// longer retire this link's members, unless its direct dials or its
    /// listener still go through it. Every place that unbinds the hub
    /// comes through here.
    pub(super) fn forget_hub_port(&self) {
        #[cfg(feature = "sc-tls")]
        {
            let Some(hub) = self.observer.port_tls.locked().take() else {
                return;
            };
            if !self.direct_through(&hub) {
                hub.unbind_direct(&self.direct_membership);
            }
        }
    }

    /// Whether this link's direct dials or its direct listener go through
    /// `port`, whose activations must then keep retiring its members.
    #[cfg(feature = "sc-tls")]
    pub(super) fn direct_through(&self, port: &crate::sc_tls::ScPortTls) -> bool {
        let dials = (self.direct.as_ref()).and_then(|shared| shared.port.locked().clone());
        dials.is_some_and(|dials| dials.same(port)) || self.direct_intake.listens_through(port)
    }

    /// The wait [`with_disconnect_wait`](Self::with_disconnect_wait) set.
    pub fn disconnect_wait(&self) -> Duration {
        self.disconnect_wait
    }

    /// Say which hub URIs this transport dials, for its Network Port to
    /// report (builder-style; empty by default, as for a socket the
    /// application dialled itself). `ScHubDialer` (feature `sc-tls`) sets
    /// them. `failover` is empty when there is no failover hub.
    pub fn with_hub_uris(
        mut self,
        primary: impl Into<String>,
        failover: impl Into<String>,
    ) -> Self {
        self.hub_uris = (primary.into(), failover.into());
        self
    }

    /// Refuse a disconnect wait outside 1 to 300 seconds.
    pub(super) fn check_disconnect_wait(&self) -> Result<(), Error> {
        check_disconnect_wait(self.disconnect_wait)
    }

    /// The settings this transport starts with, as its port reports them.
    pub(super) fn port_settings(&self) -> ScPortSettings {
        let mut settings = ScPortSettings::default();
        settings.primary_hub_uri = self.hub_uris.0.clone();
        settings.failover_hub_uri = self.hub_uris.1.clone();
        if let Some(reconnect) = &self.reconnect_config {
            reconnect.describe(&mut settings);
        }
        settings.connect_wait = Duration::from_millis(self.connect_timeout_ms);
        settings.disconnect_wait = self.disconnect_wait;
        settings.heartbeat = Duration::from_millis(self.heartbeat_interval_ms);
        settings.max_bvlc_length = crate::sc_limits::DEFAULT_MAX_BVLC_LENGTH.into();
        settings.max_npdu_length = crate::sc_limits::LOCAL_RECEIVE_NPDU_CAPACITY.into();
        settings.direct_initiate = self.direct.is_some();
        #[cfg(feature = "sc-tls")]
        if self.direct_listener_shutdown.is_some() {
            settings.direct_accept_uris = Some(self.advertised_uris.clone());
        }
        settings.device_uuid = self.device_uuid;
        settings
    }
}

/// Refuse a wait for a Disconnect-ACK outside 1 to 300 seconds: the check
/// a transport's start and an SC link spec's both make.
pub(crate) fn check_disconnect_wait(wait: Duration) -> Result<(), Error> {
    if !(MIN_DISCONNECT_WAIT..=MAX_DISCONNECT_WAIT).contains(&wait) {
        return Err(Error::invalid_config(
            "BACnet/SC disconnect wait must be 1 to 300 seconds",
        ));
    }
    Ok(())
}

impl ScPortStatus for ScLinkMonitor {
    fn hub_connector_state(&self) -> ScHubConnectorState {
        self.observer.hub_connector_state(*self.state.borrow())
    }

    fn vmac(&self) -> Option<Vmac> {
        self.connection_status().vmac
    }

    fn settings(&self) -> Option<ScPortSettings> {
        self.observer.settings()
    }

    fn hub_connection(&self, hub: ScActiveHub) -> BACnetSCHubConnection {
        self.observer.records().hub_connection(hub)
    }

    fn direct_connections(&self) -> Vec<BACnetSCDirectConnection> {
        self.observer.records().direct_connections()
    }

    #[cfg(feature = "sc-tls")]
    fn failed_requests(&self) -> Vec<BACnetSCFailedConnectionRequest> {
        self.observer.records().failed_requests()
    }

    fn lend_clock(&self, clock: ScPortClock) {
        self.observer.records().lend_clock(clock);
    }

    #[cfg(feature = "sc-tls")]
    fn can_change(&self) -> bool {
        self.port_tls(true).is_some()
    }

    #[cfg(feature = "sc-tls")]
    fn prepare(&self, changes: &ScPortChanges) -> Result<Box<dyn ScPortSwap>, ScPortRefusal> {
        let (port, built) = self
            .port_tls(true)
            .ok_or_else(ScPortRefusal::not_changeable)?;
        port.prepare(changes, built)
    }

    #[cfg(feature = "sc-tls")]
    fn certificates(&self) -> Result<ScPortCertificatePems, ScPortRefusal> {
        self.lent_port()?.0.certificates()
    }

    #[cfg(feature = "sc-tls")]
    fn signing_request(&self) -> Result<Vec<u8>, ScPortRefusal> {
        let (port, built) = self.lent_port()?;
        crate::sc_tls::port_request(&port.config(), built.device_uuid)
    }

    #[cfg(feature = "sc-tls")]
    fn restore(&self, stored: &ScPortChanges) -> Result<ScPortRestore, ScPortRefusal> {
        let (port, _) = self
            .port_tls(false)
            .ok_or_else(ScPortRefusal::not_changeable)?;
        port.restore_at_start(stored)
    }
}

#[cfg(feature = "sc-tls")]
impl ScLinkMonitor {
    /// [`port_tls`](Self::port_tls) to read what runs, or why nothing can
    /// be read.
    fn lent_port(&self) -> Result<(crate::sc_tls::ScPortTls, BuiltWith), ScPortRefusal> {
        self.port_tls(false).ok_or_else(|| {
            ScPortRefusal::unfit(
                "the link does not make every connection through one port TLS configuration \
                 (ScPortTls), so it names no certificates it runs",
            )
        })
    }
}

#[cfg(feature = "sc-tls")]
impl ScLinkMonitor {
    /// The configuration every connection of the started link was made
    /// through (hub dials, and direct dials and accepts, which unbind it
    /// when given another), with what the link was built with; for `changes`, only with reconnects on, which the sweep after
    /// an activation needs. `None` otherwise, and before the link starts.
    fn port_tls(&self, changes: bool) -> Option<(crate::sc_tls::ScPortTls, BuiltWith)> {
        let port = self.observer.port_tls.locked().clone()?;
        let settings = self.observer.settings()?;
        let built = BuiltWith {
            initiate: settings.direct_initiate,
            accept: settings.direct_accept_uris.is_some(),
            device_uuid: settings.device_uuid,
        };
        (settings.reconnects || !changes).then_some((port, built))
    }
}

impl ScObserver {
    /// What the receive loop watches for an activation's sweep; `None`
    /// for a link not bound to a port's TLS configuration.
    pub(super) fn port_sweeps(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        #[cfg(feature = "sc-tls")]
        return (self.port_tls.locked().as_ref()).map(crate::sc_tls::ScPortTls::sweeps);
        #[cfg(not(feature = "sc-tls"))]
        None
    }
}

/// Resolves when an activation asks for the hub connection to be made
/// again; never without a port's TLS configuration.
pub(super) async fn swept(sweeps: &mut Option<tokio::sync::watch::Receiver<u64>>) -> Option<()> {
    match sweeps {
        Some(sweeps) => sweeps.changed().await.ok(),
        None => std::future::pending().await,
    }
}

#[cfg(feature = "sc-tls")]
impl ScTransport<crate::sc_tls::TlsWebSocket> {
    /// Dial the hub through `port` from now on: what
    /// [`ScPortTls::connect`](crate::sc_tls::ScPortTls::connect) sets.
    pub(crate) fn bind_port_tls(&self, port: crate::sc_tls::ScPortTls) {
        port.bind_direct(&self.direct_membership);
        *self.observer.port_tls.locked() = Some(port);
    }
}
