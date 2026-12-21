//! Hub-connector observability as data (#959): which hub is active, a
//! structured event stream, and a link-status snapshot with heartbeat timing.
//!
//! The tracing lines stay; these mirror them for programs such as a TUI. An
//! event is sent with a synchronous broadcast send, so the connector never
//! waits for a subscriber: one that falls more than [`SC_EVENT_CAPACITY`]
//! events behind gets `RecvError::Lagged` and the oldest events are lost.

use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use bacnet_types::enums::{ErrorClass, ErrorCode, ScHubConnectorState};
use bacnet_types::error::Error;
use bacnet_types::sc_port::ScPortSettings;
use bacnet_types::sync::MutexExt;
use tokio::sync::{Mutex, broadcast, watch};
use tokio::time::Instant;

use crate::sc_frame::{ScBvlcResult, ScFunction, ScMessage, Vmac, decode_sc_bvlc_result};

use super::port_records::ScPortRecorder;
use super::{
    ScConnectError, ScConnection, ScConnectionState, ScDialStage, ScTlsFailure, ScTransport,
    ScWebSocketErrorKind, WebSocketPort,
};

/// Events a subscriber can fall behind by before it starts losing the oldest.
pub const SC_EVENT_CAPACITY: usize = 64;

// Defined beside the Network Port's view of the link, which names a hub
// the same way (#2852).
pub use bacnet_types::sc_port::ScActiveHub;

/// Why a hub connection ended or a connect attempt failed.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScDisconnectCause {
    /// This node closed the connection: the transport was stopped or
    /// aborted, or its port's activation changed the TLS configuration the
    /// connection was made under, and recovery dials again (#2852).
    LocalClose,
    /// The hub closed it with a Disconnect-Request.
    PeerClose,
    /// Nothing arrived from the hub within the heartbeat timeout. Annex
    /// AB.6.3 has the connecting node probe an idle link with Heartbeat-Request;
    /// dropping the connection when the silence outlasts the timeout is this
    /// stack's local policy.
    HeartbeatTimeout,
    /// A TCP, TLS or WebSocket failure of the given kind. A WebSocket the
    /// hub closed with a status code is [`Self::WebSocketClosed`]; one closed
    /// without a status is [`ScWebSocketErrorKind::Closed`] here, and one that
    /// ended with no close frame is [`ScWebSocketErrorKind::StreamEnded`].
    WebSocket(ScWebSocketErrorKind),
    /// The hub closed the WebSocket with a close frame carrying this status
    /// code (#2438). Annex AB.7.5.5 maps the status to an error code; see
    /// [`Self::error_code`].
    #[non_exhaustive]
    WebSocketClosed {
        /// The WebSocket close status code, such as 1001 for a hub going
        /// away.
        close_status: u16,
    },
    /// A TLS failure the TLS library explained: a certificate this node
    /// refused, or an alert from the hub refusing this node (Annex AB.7.4).
    Tls(ScTlsFailure),
    /// The hub answered with a BVLC-Result NAK: to the Connect-Request while
    /// connecting, or a NAK that ends a live connection (Annex AB.6).
    #[non_exhaustive]
    Nak {
        /// The BVLC function the NAK answers.
        result_for: ScFunction,
        /// Error class carried by the NAK.
        error_class: ErrorClass,
        /// Error code carried by the NAK.
        error_code: ErrorCode,
    },
    /// The hub dial (host lookup, TCP, TLS and WebSocket upgrade) did not
    /// finish within the connect timeout (#1839).
    #[non_exhaustive]
    DialTimeout {
        /// The step the dial was in, when the dialler reports it.
        stage: Option<ScDialStage>,
    },
    /// The WebSocket opened, but no Connect-Accept answered the
    /// Connect-Request within the connect timeout (#1839).
    ConnectAcceptTimeout,
    /// The server answered the WebSocket upgrade with this HTTP status
    /// instead of switching protocols: often a proxy or load balancer in
    /// the path, such as a 502 from one that cannot reach the hub (#1839).
    #[non_exhaustive]
    UpgradeRefused {
        /// The HTTP status code.
        http_status: u16,
    },
    /// A BVLC-Result that could not be decoded.
    MalformedResult,
    /// A reply to the Connect-Request that does not complete it: a
    /// mismatched Connect-Accept or a BVLC-Result ACK.
    UnexpectedConnectReply,
    /// A rejection NAK could not be sent within the remaining heartbeat
    /// budget, so the socket was retired.
    RejectionExpired,
    /// Any other failure, with its text. The text is for diagnostics only:
    /// it is not stable and should not be matched on.
    Other(String),
}

impl ScDisconnectCause {
    /// Classify a connect-path or WebSocket error.
    ///
    /// A bare [`Error::Timeout`] reads as [`Self::ConnectAcceptTimeout`],
    /// since a dial run through [`dial_within`](super::dial_within) times out
    /// as [`ScConnectError::DialTimeout`]. A custom connector that returns
    /// `Error::Timeout` itself for a slow dial is therefore reported as a
    /// Connect-Accept timeout.
    pub fn from_error(error: &Error) -> Self {
        // A dial's timeout is typed; the bare timeout is the Connect-Request's.
        if let Error::Timeout(_) = error {
            return Self::ConnectAcceptTimeout;
        }
        match ScConnectError::from_error(error) {
            Some(ScConnectError::HandshakeNak {
                result_for,
                error_class,
                error_code,
                ..
            }) => Self::Nak {
                result_for: *result_for,
                error_class: ErrorClass::from_raw(*error_class),
                error_code: ErrorCode::from_raw(*error_code),
            },
            Some(ScConnectError::MalformedBvlcResult { .. }) => Self::MalformedResult,
            Some(
                ScConnectError::UnexpectedResultAck { .. } | ScConnectError::ConnectAcceptMismatch,
            ) => Self::UnexpectedConnectReply,
            Some(ScConnectError::DialTimeout { stage, .. }) => Self::DialTimeout { stage: *stage },
            Some(ScConnectError::WebSocket { tls: Some(tls), .. }) => Self::Tls(*tls),
            Some(ScConnectError::WebSocket {
                http_status: Some(http_status),
                ..
            }) => Self::UpgradeRefused {
                http_status: *http_status,
            },
            Some(ScConnectError::WebSocket {
                kind: ScWebSocketErrorKind::Closed,
                close_status: Some(close_status),
                ..
            }) => Self::WebSocketClosed {
                close_status: *close_status,
            },
            Some(ScConnectError::WebSocket { kind, .. }) => Self::WebSocket(*kind),
            None => Self::Other(error.to_string()),
        }
    }

    /// The cause when a received message moved a live connection to
    /// Disconnected.
    fn from_received(msg: &ScMessage) -> Self {
        match msg.function {
            ScFunction::DisconnectRequest => Self::PeerClose,
            // Completes a Disconnect-Request this node sent.
            ScFunction::DisconnectAck => Self::LocalClose,
            _ => match decode_sc_bvlc_result(msg) {
                // Even refused, our Disconnect-Request ends the connection.
                Ok(ScBvlcResult::Nak {
                    result_for: ScFunction::DisconnectRequest,
                    ..
                }) => Self::LocalClose,
                Ok(ScBvlcResult::Nak {
                    result_for,
                    error_class,
                    error_code,
                    ..
                }) => Self::Nak {
                    result_for,
                    error_class: ErrorClass::from_raw(error_class),
                    error_code: ErrorCode::from_raw(error_code),
                },
                _ => Self::MalformedResult,
            },
        }
    }
}

/// A hub-connector event, in the order the connector acts.
///
/// - Recovery after losing a hub runs in rounds; each round tries the
///   primary first, then the failover hub when one is configured. Losing the
///   primary while both hubs are down reads `Disconnected`, then per round
///   `ReconnectAttempt` and `ConnectFailed` for the primary, followed by
///   `ReconnectAttempt`, `FailoverEngaged` and `ConnectFailed` for the
///   failover hub (a failover dial that fails ends before `FailoverEngaged`).
///   When the failover hub accepts, `Connected` takes the place of its
///   `ConnectFailed`. Both `ReconnectAttempt` events of a round carry its
///   number and its one backoff; the number saturates at `u32::MAX`.
/// - Each `ConnectFailed` is one socket that failed. When the failover
///   connector's dial fails and an unused preconfigured failover socket is
///   left, the same attempt goes on with that socket, so one
///   `ReconnectAttempt` can read two `ConnectFailed` events.
/// - A primary restore reads `PrimaryRestored`, then `Connected` on the
///   primary. The replaced failover connection gets no `Disconnected`.
/// - While on the failover hub, each restore probe of the primary that
///   fails reads `PrimaryRestoreFailed`: at most one per restore interval,
///   since the next probe waits a full interval after this one ends.
/// - A stop during a reconnect backoff ends the stream without a terminal
///   event: the last one is `Disconnected` or the latest `ConnectFailed`.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScEvent {
    /// A hub connection was established and is now the one in use.
    #[non_exhaustive]
    Connected {
        /// The hub it is to.
        hub: ScActiveHub,
        /// The hub's VMAC from its Connect-Accept, which names the device
        /// hosting the hub function (Annex AB.5.3.1).
        hub_vmac: Vmac,
    },
    /// The hub connection in use ended.
    #[non_exhaustive]
    Disconnected {
        /// The hub it was to.
        hub: ScActiveHub,
        /// Why it ended.
        cause: ScDisconnectCause,
    },
    /// A connect attempt failed before the connection was established.
    #[non_exhaustive]
    ConnectFailed {
        /// The hub being dialled.
        hub: ScActiveHub,
        /// Why it failed.
        cause: ScDisconnectCause,
    },
    /// A reconnect round is dialling `hub`.
    #[non_exhaustive]
    ReconnectAttempt {
        /// The hub being dialled.
        hub: ScActiveHub,
        /// The round number, from 1, saturating at `u32::MAX`.
        attempt: u32,
        /// The jittered delay waited once at the start of this round.
        backoff: Duration,
    },
    /// The connector holds a socket to the failover hub and is about to send
    /// it a Connect-Request, because the primary could not be reached (Annex
    /// AB.5.2): at start-up, or in a reconnect round after the primary's
    /// attempt failed. It comes before the handshake, so `ConnectFailed` may
    /// follow, and a long outage can report it once per round.
    FailoverEngaged,
    /// The primary hub is back and has taken over from the failover hub.
    PrimaryRestored,
    /// A probe of the primary hub, made while on the failover hub, failed;
    /// the failover connection stays in use (#1828).
    #[non_exhaustive]
    PrimaryRestoreFailed {
        /// Why the probe failed, sorted as for `ConnectFailed`.
        cause: ScDisconnectCause,
    },
    /// Reconnection stopped; the transport stays disconnected.
    #[non_exhaustive]
    ReconnectGaveUp {
        /// The last round in this episode that dialled a hub, the highest
        /// `attempt` number reported; zero when none did.
        attempts: u32,
    },
}

/// A snapshot of the hub link, from [`ScTransport::connection_status`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScLinkStatus {
    /// The connection state.
    pub state: ScConnectionState,
    /// The hub of the connection in use or, while reconnecting, the hub
    /// being dialled; `None` before the first connect attempt.
    pub active_hub: Option<ScActiveHub>,
    /// The connected hub's VMAC from Connect-Accept; `None` when not connected.
    pub hub_vmac: Option<Vmac>,
    /// The VMAC this node's latest hub connection used, kept after it
    /// ends; `None` before the first. A hub that refuses a VMAC as a
    /// duplicate makes the node draw another (Annex AB.6.2.2), so this can
    /// differ from the configured one (#2852).
    pub vmac: Option<Vmac>,
    /// Time since the last message accepted from the hub, the idle time
    /// the heartbeat timer measures (Annex AB.6.3); `None` when not connected.
    pub heartbeat_age: Option<Duration>,
    /// Round-trip time of the latest answered Heartbeat-Request on this
    /// connection. Heartbeats go out only on an idle link, so a busy link
    /// may have none.
    pub heartbeat_rtt: Option<Duration>,
    /// The TLS key-exchange policy the hub connection was made under
    /// (#2871); `None` when not connected, or when the port is not a TLS
    /// connection of this stack. `ClassicalOnly` here, with a configuration
    /// that asked for `PreferHybrid`, is the FIPS fall-back described on
    /// [`ScKeyExchangePolicy`](super::ScKeyExchangePolicy).
    pub key_exchange_policy: Option<super::ScKeyExchangePolicy>,
    /// The key-exchange group the hub connection's handshake settled on;
    /// `None` as for the policy, or when the TLS library named none.
    pub key_exchange: Option<super::ScKeyExchangeGroup>,
}

#[derive(Default)]
struct Link {
    connected: bool,
    hub: Option<ScActiveHub>,
    hub_vmac: Option<Vmac>,
    /// The local VMAC of the latest connection; kept across a disconnect.
    vmac: Option<Vmac>,
    last_activity: Option<Instant>,
    heartbeat_sent: Option<Instant>,
    heartbeat_rtt: Option<Duration>,
    tls: Option<super::ScLinkTls>,
}

/// Event sender and link bookkeeping, shared by the transport and its
/// receive loop. The link mutex is a leaf: nothing else is locked or
/// awaited while it is held.
pub(super) struct ScObserver {
    events: broadcast::Sender<ScEvent>,
    link: StdMutex<Link>,
    /// The settings the link started with, for its Network Port (#2852);
    /// a leaf like `link`.
    settings: StdMutex<Option<ScPortSettings>>,
    /// The connection records for the port's status rows (#2852), fed
    /// beside the events: a row must not lose what a slow subscriber does.
    records: Arc<ScPortRecorder>,
    /// The TLS configuration the link dials its hub through, when it was
    /// built on one ([`crate::sc_tls::ScPortTls::connect`], #2852); a leaf.
    #[cfg(feature = "sc-tls")]
    pub(super) port_tls: StdMutex<Option<crate::sc_tls::ScPortTls>>,
}

impl ScObserver {
    pub(super) fn new() -> Self {
        Self {
            events: broadcast::channel(SC_EVENT_CAPACITY).0,
            link: StdMutex::new(Link::default()),
            settings: StdMutex::new(None),
            records: Arc::new(ScPortRecorder::new()),
            #[cfg(feature = "sc-tls")]
            port_tls: StdMutex::new(None),
        }
    }

    /// The link's connection records.
    pub(super) fn records(&self) -> Arc<ScPortRecorder> {
        Arc::clone(&self.records)
    }

    /// Keep `settings`, what the link starts with, for its port's rows.
    pub(super) fn record_settings(&self, settings: ScPortSettings) {
        *self.settings.locked() = Some(settings);
    }

    /// The settings [`record_settings`](Self::record_settings) kept.
    pub(super) fn settings(&self) -> Option<ScPortSettings> {
        self.settings.locked().clone()
    }

    /// The hub connector's state for the port's row: connected, and to
    /// which hub, or not.
    pub(super) fn hub_connector_state(&self, state: ScConnectionState) -> ScHubConnectorState {
        let link = self.link();
        match (state, link.connected, link.hub) {
            (ScConnectionState::Connected, true, Some(ScActiveHub::Primary)) => {
                ScHubConnectorState::CONNECTED_TO_PRIMARY
            }
            (ScConnectionState::Connected, true, Some(ScActiveHub::Failover)) => {
                ScHubConnectorState::CONNECTED_TO_FAILOVER
            }
            _ => ScHubConnectorState::NO_HUB_CONNECTION,
        }
    }

    fn link(&self) -> std::sync::MutexGuard<'_, Link> {
        self.link.locked()
    }

    fn emit(&self, event: ScEvent) {
        // No receivers is not an error worth reporting.
        let _ = self.events.send(event);
    }

    /// Mark the link connected with `local_vmac` as this node's VMAC and
    /// report it. A handshake always learns the hub VMAC, so without one
    /// neither happens: the flag and the event stay paired.
    pub(super) fn connected(
        &self,
        hub: ScActiveHub,
        hub_vmac: Option<Vmac>,
        local_vmac: Vmac,
        tls: Option<super::ScLinkTls>,
    ) {
        let Some(hub_vmac) = hub_vmac else {
            return;
        };
        {
            let mut link = self.link();
            *link = Link {
                connected: true,
                hub: Some(hub),
                hub_vmac: Some(hub_vmac),
                vmac: Some(local_vmac),
                last_activity: Some(Instant::now()),
                tls,
                ..Link::default()
            };
        }
        self.records.hub_connected(hub);
        self.emit(ScEvent::Connected { hub, hub_vmac });
    }

    /// Report the live connection's end once, whichever path sees it first.
    /// Always clears the per-connection fields, so a late call (stop after a
    /// reconnect that raced it) leaves a consistent status.
    pub(super) fn disconnected(&self, cause: ScDisconnectCause) {
        let (was_connected, hub) = {
            let mut link = self.link();
            let was_connected = link.connected;
            let hub = link.hub;
            *link = Link {
                hub,
                vmac: link.vmac,
                ..Link::default()
            };
            (was_connected, hub)
        };
        if let (true, Some(hub)) = (was_connected, hub) {
            self.records.hub_disconnected(hub, &cause);
            self.emit(ScEvent::Disconnected { hub, cause });
        }
    }

    pub(super) fn disconnected_by(&self, msg: &ScMessage) {
        self.disconnected(ScDisconnectCause::from_received(msg));
    }

    /// Mark the live connection Disconnected, then report why.
    pub(super) async fn lose(
        &self,
        conn: &Mutex<ScConnection>,
        state_tx: &watch::Sender<ScConnectionState>,
        cause: ScDisconnectCause,
    ) {
        {
            let mut c = conn.lock().await;
            c.state = ScConnectionState::Disconnected;
            state_tx.send_replace(c.state);
        }
        self.disconnected(cause);
    }

    /// Mark the live connection Disconnected after a malformed BVLC-Result,
    /// then report why: the hub's fault, or a local close when it answered
    /// this node's own Disconnect-Request (the connection was Disconnecting,
    /// which only a stop enters). Returns true for the latter, as the
    /// receive task then ends rather than reconnect, as after a sound answer
    /// (#3160).
    pub(super) async fn lose_to_malformed_result(
        &self,
        conn: &Mutex<ScConnection>,
        state_tx: &watch::Sender<ScConnectionState>,
    ) -> bool {
        let disconnecting = {
            let mut c = conn.lock().await;
            let disconnecting = c.state == ScConnectionState::Disconnecting;
            c.state = ScConnectionState::Disconnected;
            state_tx.send_replace(c.state);
            disconnecting
        };
        self.disconnected(if disconnecting {
            ScDisconnectCause::LocalClose
        } else {
            ScDisconnectCause::MalformedResult
        });
        disconnecting
    }

    pub(super) fn connect_failed(&self, hub: ScActiveHub, error: &Error) {
        let cause = ScDisconnectCause::from_error(error);
        self.records.hub_connect_failed(hub, &cause);
        self.emit(ScEvent::ConnectFailed { hub, cause });
    }

    pub(super) fn reconnect_attempt(&self, hub: ScActiveHub, attempt: u32, backoff: Duration) {
        self.link().hub = Some(hub);
        self.emit(ScEvent::ReconnectAttempt {
            hub,
            attempt,
            backoff,
        });
    }

    pub(super) fn failover_engaged(&self) {
        self.link().hub = Some(ScActiveHub::Failover);
        self.emit(ScEvent::FailoverEngaged);
    }

    /// The start failed, or was dropped, before it connected: the link reads
    /// as it did before, never connected, with no hub and no settings
    /// (#3027). The events stay sent.
    pub(super) fn start_failed(&self) {
        *self.link() = Link::default();
        *self.settings.locked() = None;
        self.records.reset();
    }

    /// The primary took over: this node leaves the failover hub in order,
    /// which gets no `Disconnected` event but does end its record.
    pub(super) fn primary_restored(&self) {
        self.records
            .hub_disconnected(ScActiveHub::Failover, &ScDisconnectCause::LocalClose);
        self.emit(ScEvent::PrimaryRestored);
    }

    pub(super) fn primary_restore_failed(&self, error: &Error) {
        let cause = ScDisconnectCause::from_error(error);
        self.records
            .hub_connect_failed(ScActiveHub::Primary, &cause);
        self.emit(ScEvent::PrimaryRestoreFailed { cause });
    }

    pub(super) fn gave_up(&self, attempts: u32) {
        self.emit(ScEvent::ReconnectGaveUp { attempts });
    }

    /// A message from the hub was accepted: the heartbeat idle time restarts.
    pub(super) fn activity(&self) {
        self.link().last_activity = Some(Instant::now());
    }

    pub(super) fn heartbeat_sent(&self) {
        self.link().heartbeat_sent = Some(Instant::now());
    }

    /// The outstanding Heartbeat-Request was answered.
    pub(super) fn heartbeat_acked(&self) {
        let now = Instant::now();
        let mut link = self.link();
        link.last_activity = Some(now);
        if let Some(sent) = link.heartbeat_sent.take() {
            link.heartbeat_rtt = Some(now.saturating_duration_since(sent));
        }
    }

    pub(super) fn tls_session(&self) -> Option<Arc<super::ScTlsSession>> {
        self.link().tls.as_ref()?.session().cloned()
    }

    fn status(&self, state: ScConnectionState) -> ScLinkStatus {
        let link = self.link();
        ScLinkStatus {
            state,
            active_hub: link.hub,
            hub_vmac: link.hub_vmac,
            vmac: link.vmac,
            heartbeat_age: link.last_activity.map(|at| at.elapsed()),
            heartbeat_rtt: link.heartbeat_rtt,
            key_exchange_policy: link.tls.as_ref().map(super::ScLinkTls::key_exchange_policy),
            key_exchange: link.tls.as_ref().and_then(super::ScLinkTls::key_exchange),
        }
    }

    fn subscribe(&self) -> broadcast::Receiver<ScEvent> {
        self.events.subscribe()
    }
}

impl<W: WebSocketPort> ScTransport<W> {
    /// Subscribe to hub-connector events: connects, disconnects with their
    /// cause, reconnect attempts, failover and primary restore.
    ///
    /// Subscribe before [`start`](crate::port::TransportPort::start) to see
    /// the first connection. Unlike
    /// [`connection_state_changes`](Self::connection_state_changes), events
    /// do not coalesce, but a receiver more than [`SC_EVENT_CAPACITY`] events
    /// behind loses the oldest (`RecvError::Lagged`); the connector never
    /// waits for it.
    pub fn connection_events(&self) -> broadcast::Receiver<ScEvent> {
        self.observer.subscribe()
    }

    /// A snapshot of the hub link: state, active hub, hub VMAC and heartbeat
    /// timing. It never waits on the connection lock or the receive loop, so
    /// it can be polled as often as a UI redraws.
    pub fn connection_status(&self) -> ScLinkStatus {
        self.observer.status(*self.state_tx.borrow())
    }

    /// What the hub connection's TLS session negotiated (#2871): `None`
    /// when not connected, or when the port reports no session.
    pub fn tls_session(&self) -> Option<Arc<super::ScTlsSession>> {
        self.observer.tls_session()
    }

    /// A handle on this transport's events and link status that stays with
    /// an owner the transport is handed to (#1946); see [`ScLinkMonitor`].
    pub fn link_monitor(&self) -> ScLinkMonitor {
        ScLinkMonitor {
            observer: Arc::clone(&self.observer),
            state: self.state_tx.subscribe(),
        }
    }
}

/// One [`ScTransport`]'s hub-connector events and link status, for code that
/// no longer holds the transport, such as the owner of an endpoint node
/// built over it (#1946).
///
/// It reads the same event stream and snapshot as
/// [`ScTransport::connection_events`] and
/// [`ScTransport::connection_status`], before start, while running and after
/// stop. Clones share them. A handle keeps the event stream open: receivers
/// end once the transport and every handle are gone.
#[derive(Clone)]
pub struct ScLinkMonitor {
    pub(super) observer: Arc<ScObserver>,
    pub(super) state: watch::Receiver<ScConnectionState>,
}

impl ScLinkMonitor {
    /// Subscribe to the hub-connector events, as
    /// [`ScTransport::connection_events`] does. Subscribe before the
    /// transport starts to see its first connection.
    pub fn connection_events(&self) -> broadcast::Receiver<ScEvent> {
        self.observer.subscribe()
    }

    /// The report [`ScTransport::tls_session`] returns.
    pub fn tls_session(&self) -> Option<Arc<super::ScTlsSession>> {
        self.observer.tls_session()
    }

    /// The snapshot [`ScTransport::connection_status`] returns.
    pub fn connection_status(&self) -> ScLinkStatus {
        self.observer.status(*self.state.borrow())
    }

    /// How many direct connection records the Network Port got with an
    /// empty URI (#2852), counted as each was kept: a peer's
    /// Address-Resolution-ACK gave one longer than
    /// [`MAX_URI_OCTETS`](bacnet_types::sc_port::MAX_URI_OCTETS) or not
    /// printable ASCII. The dial itself was not refused for it.
    pub fn direct_uris_not_shown(&self) -> u64 {
        self.observer.records.blanked_uris()
    }
}

impl std::fmt::Debug for ScLinkMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScLinkMonitor")
            .field("status", &self.connection_status())
            .finish()
    }
}

#[cfg(test)]
#[path = "observability_tests.rs"]
mod tests;
