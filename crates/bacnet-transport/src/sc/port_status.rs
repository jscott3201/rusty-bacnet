//! What a BACnet/SC transport lends its Network Port object (#2852): the
//! settings it started with and a live view of its hub connector, through
//! [`ScPortStatus`].
//!
//! The settings are recorded once, when the transport starts; the
//! connector state and the VMAC are read from the observer, a leaf lock
//! held only for a copy, so a read under the database guard never waits on
//! the link.

use std::time::Duration;

#[cfg(feature = "sc-tls")]
use bacnet_types::constructed::BACnetSCFailedConnectionRequest;
use bacnet_types::constructed::{BACnetSCDirectConnection, BACnetSCHubConnection};
use bacnet_types::enums::ScHubConnectorState;
use bacnet_types::error::Error;
use bacnet_types::sc_port::{ScActiveHub, ScPortClock, ScPortSettings, ScPortStatus};

use super::{ScLinkMonitor, ScTransport, WebSocketPort};
use crate::sc_frame::Vmac;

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
            settings.reconnects = true;
            settings.minimum_reconnect = Duration::from_millis(reconnect.initial_delay_ms);
            settings.maximum_reconnect = Duration::from_millis(reconnect.max_delay_ms);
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
}
