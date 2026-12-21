//! BACnet/SC (Secure Connect) transport per ASHRAE 135-2020 Annex AB.
//!
//! Hub-and-spoke topology over WebSocket + TLS 1.3.
//! The actual WebSocket I/O is abstracted behind the [`WebSocketPort`] trait
//! so the connection state machine can be tested without a TLS stack.

// The test modules take it through `use super::*`.
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

#[cfg(test)]
use bytes::Bytes;
use bytes::BytesMut;
use tokio::sync::{Mutex, mpsc, watch};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use crate::port::{DataAttribute, ReceivedNpdu, TransportPort};
use crate::sc_frame::{BROADCAST_VMAC, ScFunction, Vmac, decode_sc_message, encode_sc_message};
#[cfg(test)]
use crate::sc_frame::{ScMessage, decode_sc_bvlc_result};
use bacnet_npdu::NpduLimits;
use bacnet_types::data_link::DataLink;
use bacnet_types::error::{Error, Lifecycle};
use bacnet_types::sync::MutexExt;

mod address_resolution;
mod advertisement;
mod cause_code;
mod config;
mod connect_result;
mod connection;
mod connector;
mod control_admission;
pub(crate) mod control_rate;
mod data_attributes;
pub(crate) mod diagnostic_throttle;
mod direct_backoff;
pub(crate) mod direct_discovery;
pub(crate) mod direct_egress;
pub(crate) mod direct_membership;
mod direct_pool;
pub(crate) mod direct_receive;
pub(crate) mod direct_socket;
mod egress_limits;
mod empty_npdu;
mod errors;
mod failover;
mod handshake;
pub(crate) mod heartbeat;
mod key_exchange;
pub use key_exchange::{
    ScKeyExchangeFailure, ScKeyExchangeGroup, ScKeyExchangeKind, ScKeyExchangePolicy,
    ScKeyExchangePolicyParseError, ScLinkTls, ScOtherKeyExchangeGroup,
};
mod algorithm_names;
mod authentication;
mod tls_algorithms;
mod tls_session;
// Every public item of the modules is part of the policy or session report.
pub use {authentication::*, tls_algorithms::*, tls_session::*};
#[cfg(feature = "sc-tls")]
mod peer_info;
#[cfg(feature = "sc-tls")]
pub use peer_info::ScHubPeerInfo;
#[cfg(feature = "sc-tls")]
pub(crate) mod failed_requests;
mod lifecycle;
mod loopback;
mod observability;
pub(crate) mod port_records;
pub(crate) mod port_status;
pub(crate) mod record_dates;
pub use observability::ScLinkMonitor;
pub use observability::{SC_EVENT_CAPACITY, ScActiveHub, ScDisconnectCause, ScEvent, ScLinkStatus};
use observability::{ScDisconnectCause as Cause, ScObserver};
pub(crate) mod npdu_admission;
mod peer_chain_limit;
pub use peer_chain_limit::ScPeerChainLimit;
mod hub_identity;
pub use hub_identity::{
    ScHubCheck, ScHubKeyPins, ScHubNameCheck, ScHubNameCheckParseError, ScKeyPin,
    ScKeyPinParseError,
};
mod proprietary;
mod random48;
mod reconnect;
mod recovery;
mod rejection;
mod send;
mod source_admission;
mod tap;
use tap::{TappedSocket, tapped_connector};
mod unknown_function;
pub use connection::{ScConnection, ScConnectionState};
#[cfg(feature = "sc-tls")]
pub use connector::ScHubDialer;
use connector::WebSocketConnector;
pub use connector::dial_within;
#[cfg(feature = "sc-tls")]
pub(crate) use connector::enter_dial_stage;
pub use errors::{
    ScCertificateRejection, ScConnectError, ScDialStage, ScTlsAlert, ScTlsFailure,
    ScWebSocketErrorKind,
};
use failover::PrimaryRestoreContext;
use handshake::perform_handshake;
pub use loopback::LoopbackWebSocket;
pub use npdu_admission::{ScNpduAdmissionPolicy, ScNpduDropCounts};
pub use random48::generate_random48_vmac;
#[cfg(test)]
pub(crate) use random48::set_test_random48_vmac_generator;
pub use {control_rate::ScControlRateLimit, reconnect::ScReconnectConfig};

const DEFAULT_MAX_APDU_LENGTH: u16 = 1476;
use egress_limits::HubLimits;

/// Where the active hub socket is published: the receive loop swaps it on a
/// reconnect, failover or restore, the send methods take it under the
/// lock, and a stop takes it out for good (#2617).
pub(super) type HubSlot<W> = Arc<Mutex<Option<Arc<W>>>>;

// ---------------------------------------------------------------------------
// WebSocket abstraction
// ---------------------------------------------------------------------------

mod websocket;
#[cfg(feature = "sc-tls")]
pub(crate) use websocket::CLOSE_DATA_NOT_ACCEPTED;
pub use websocket::WebSocketPort;
pub(crate) use websocket::{CLOSE_GRACE, CLOSE_NORMAL, close_within_grace};

// ---------------------------------------------------------------------------
// BACnet/SC Transport
// ---------------------------------------------------------------------------

/// BACnet/SC transport implementing [`TransportPort`].
///
/// Node control/source/Must-Understand/missing-NPDU-payload/address-resolution/unknown-function NAKs use the
/// remaining accepted-activity heartbeat budget. On expiry the send future is dropped and the socket
/// is retired from transport-initiated I/O, including reconnect/primary restore.
/// This local policy is not a deadline for other writes or a hard real-time bound:
/// it requires a cooperative, timer-enabled runtime and available state locks.
/// Buffered bytes and application sends admitted before disconnection are not
/// rolled back. References (including the send slot until stop/drop or fresh
/// publication) may retain the socket; retirement is not immediate OS closure.
pub struct ScTransport<W: WebSocketPort> {
    /// The primary WebSocket until start takes it; a stop before start lets
    /// go of it, as the failover's.
    ws: StdMutex<Option<W>>,
    /// The active hub WebSocket for the send methods, from start on. A stop
    /// takes the socket out, which fails every later send (#2617).
    ws_shared: Option<HubSlot<TappedSocket<W>>>,
    local_vmac: Vmac,
    /// Device UUID (16 bytes, RFC 4122).
    device_uuid: [u8; 16],
    /// Advertised direct-connection URIs answered in Address-Resolution-ACKs.
    advertised_uris: Vec<String>,
    direct_intake: advertisement::DirectIntake,
    #[cfg(feature = "sc-tls")]
    direct_listener_shutdown: Option<watch::Sender<bool>>,
    /// The hub connection, kept once a start connects, and only then: a
    /// start without a socket reads it to tell a running transport from one
    /// whose start failed (#3027).
    connection: Option<Arc<Mutex<ScConnection>>>,
    /// What the hub connection lets this node send (#1665, #1696).
    hub_limits: Arc<HubLimits>,
    state_tx: watch::Sender<ScConnectionState>,
    /// The receive task, which a stop through `&self` takes and joins.
    recv_task: StdMutex<Option<JoinHandle<()>>>,
    /// One stop at a time (#2617). Shared with the receive task, which
    /// forgets a cancelled stop's mark once a reconnect succeeds (#3173).
    stop_gate: Arc<crate::stopping::StopGate>,
    /// Set by an abort through `&self` (#2617): every later send fails.
    abort_mark: Arc<lifecycle::AbortMark>,
    connect_timeout_ms: u64,
    /// How long a Disconnect-Request waits for its answer (#2852).
    disconnect_wait: std::time::Duration,
    /// The hub URIs the port reports: primary, then failover.
    hub_uris: (String, String),
    heartbeat_interval_ms: u64,
    heartbeat_timeout_ms: u64,
    failover_ws: StdMutex<Option<W>>,
    initial_hub: ScActiveHub,
    primary_connector: Option<WebSocketConnector<W>>,
    failover_connector: Option<WebSocketConnector<W>>,
    reconnect_config: Option<ScReconnectConfig>,
    npdu_admission_policy: ScNpduAdmissionPolicy,
    /// Kept, as the connection is, once a start connects.
    npdu_admission: Option<Arc<npdu_admission::ScNpduAdmission>>,
    restore_disconnect_task: Arc<StdMutex<Option<JoinHandle<()>>>>,
    observer: Arc<ScObserver>,
    direct_membership: Arc<direct_membership::DirectMembership>,
    pub(super) direct: Option<Arc<direct_discovery::DirectShared<W>>>,
    /// See [`Self::frame_tap`].
    frame_tap: crate::tap::FrameTap,
    #[cfg(test)]
    allow_test_heartbeat_timing: bool,
}

impl<W: WebSocketPort> TransportPort for ScTransport<W> {
    fn data_link(&self) -> Option<DataLink> {
        Some(DataLink::Sc)
    }

    fn supports_local_nonrouter_number_controls(&self) -> bool {
        true
    }

    fn sc_port_status(&self) -> Option<Arc<dyn bacnet_types::sc_port::ScPortStatus>> {
        Some(Arc::new(self.link_monitor()))
    }

    async fn start(&mut self) -> Result<mpsc::Receiver<ReceivedNpdu>, Error> {
        // A stop, before a start or after one, lets go of the hub sockets
        // the transport was given (#2617).
        if self.stop_gate.is_stopped() {
            return Err(Error::state(
                Lifecycle::Closed,
                "BACnet/SC transport was stopped: a stopped SC transport cannot start again",
            ));
        }
        self.check_start_settings()?;

        // Taken before anything is replaced: a second start refuses here,
        // leaving the running connection and admission as they are (#2637).
        let primary_ws = (self.ws.get_mut_locked().take()).ok_or_else(|| self.start_refused())?;

        // The capacity is the admission's aggregate cap (256, as on B/IP).
        let (npdu_tx, npdu_rx) = mpsc::channel(npdu_admission::SC_NPDU_QUEUE_CAPACITY);
        let npdu_admission = Arc::new(npdu_admission::ScNpduAdmission::new(
            self.npdu_admission_policy,
        ));
        let connection = ScConnection::new(self.local_vmac, self.device_uuid);
        let conn = Arc::new(Mutex::new(connection));
        // What the port reports (#2852), from before it reads as connected;
        // a start that doesn't connect takes it back (#3027).
        self.observer.record_settings(self.port_settings());

        // Every hub socket goes through the frame tap (tap.rs).
        let tap = &self.frame_tap;
        let primary_ws = Arc::new(TappedSocket::new(primary_ws, tap, self.initial_hub));
        let mut failover_ws = (self.failover_ws.get_mut_locked().take())
            .map(|ws| Arc::new(TappedSocket::new(ws, tap, ScActiveHub::Failover)));
        let primary_connector = (self.primary_connector.as_ref())
            .map(|dial| tapped_connector(dial, tap, ScActiveHub::Primary));
        let failover_connector = (self.failover_connector.as_ref())
            .map(|dial| tapped_connector(dial, tap, ScActiveHub::Failover));
        let state_tx = self.state_tx.clone();
        let observer = self.observer.clone();

        let (ws, active_hub) = self
            .first_connect(failover::FirstSockets {
                primary: &primary_ws,
                failover: &mut failover_ws,
                failover_connector: &failover_connector,
                conn: &conn,
                state_tx: &state_tx,
                observer: &observer,
            })
            .await?;

        // Kept only once connected: a failed start leaves none of them (#3027).
        self.npdu_admission = Some(npdu_admission.clone());
        self.connection = Some(conn.clone());

        #[cfg(feature = "sc-tls")]
        if let Some(direct) = &self.direct {
            direct.set_intake(npdu_tx.clone(), npdu_admission.clone());
        }
        let active_ws = Arc::new(Mutex::new(Some(ws.clone())));
        self.ws_shared = Some(active_ws.clone());
        self.abort_mark
            .started_on(tokio::runtime::Handle::current());
        let release = lifecycle::ReleaseOnAbort {
            slot: active_ws.clone(),
            mark: self.abort_mark.clone(),
        };

        // Receive loop (handshake already done — no ConnectAccept handling needed)
        let heartbeat_interval_ms = self.heartbeat_interval_ms;
        let heartbeat_timeout_ms = self.heartbeat_timeout_ms;
        let reconnect_config = self.reconnect_config.clone();
        let restore_disconnect_task = self.restore_disconnect_task.clone();
        let connect_timeout_ms = self.connect_timeout_ms;
        let disconnect_wait = self.disconnect_wait;
        let restore_enabled = reconnect_config.is_some();
        let restore_interval_ms = reconnect_config
            .as_ref()
            .map(|cfg| cfg.initial_delay_ms.max(1))
            .unwrap_or(heartbeat_interval_ms.max(1));

        let mut primary_ws = (self.initial_hub == ScActiveHub::Primary).then(|| primary_ws.clone());
        let mut ws_clone = ws.clone();
        let mut active_hub = active_hub;
        let hub_limits = self.hub_limits.clone();
        let stop_gate = Arc::clone(&self.stop_gate);
        let advertised_payload = self.advertised_uris.join(" ").into_bytes();
        let direct = self.direct.clone();
        let mut direct_intake = std::mem::take(&mut self.direct_intake);
        // Watched from before the task runs, so no sweep can slip past it.
        let mut sweeps = self.observer.port_sweeps();
        let task = tokio::spawn(async move {
            let _release = release;
            let mut primary_restore_interval =
                failover::restore_interval(Duration::from_millis(restore_interval_ms));
            // Last solicited-Advertisement send for the AB.3.2 anti-storm
            // rate policy. Kept across reconnects so a flap cannot reset
            // the budget into a storm.
            let mut last_solicited_advertisement: Option<Instant> = None;
            // Owner-local bound for malformed-frame diagnostics only. Kept
            // across reconnects so a flap cannot reset log suppression into
            // a flood. Never changes accept/NAK/silence decisions: at most
            // one diagnostic per second, first occurrence always emits.
            let mut malformed_diag = diagnostic_throttle::DiagnosticThrottle::new();
            // Separate reconnect log budget, retained across episodes. Only
            // per-attempt notices are gated, never lifecycle outcomes or I/O.
            let mut reconnect_diag = diagnostic_throttle::DiagnosticThrottle::new();
            // Whether recovery keeps a lost hub's socket for its next Connect
            // rather than giving it up with a close (recovery.rs, #2520).
            let connectors = [primary_connector.is_some(), failover_connector.is_some()];
            let keeps = |hub| recovery::retries_lost_socket(restore_enabled, hub, connectors);

            'transport: loop {
                let mut current_reusable = true;
                // One candidate per active-connection epoch. Dropping this
                // future cancels dial/handshake without a detached task.
                let mut primary_attempt: Option<failover::PrimaryAttempt<TappedSocket<W>>> = None;
                let mut connection_states = state_tx.subscribe();
                // Heartbeats run off one deadline measured from the last
                // accepted inbound BVLC (#2124). With no heartbeat outstanding
                // it is when the next one is due; with one outstanding it is
                // when the link counts as dead. A fixed tick that checked both
                // in one pass could skip a beat and then send and give up
                // together, leaving the ACK almost no time. The deadline is on
                // tokio's clock so it follows a paused test clock too.
                let mut last_bvlc_received = tokio::time::Instant::now();
                let mut pending_heartbeat_id = None;
                let heartbeat_ms = (heartbeat_interval_ms, heartbeat_timeout_ms);
                // Armed for real at the top of the loop.
                let heartbeat_sleep = tokio::time::sleep_until(last_bvlc_received);
                tokio::pin!(heartbeat_sleep);

                loop {
                    let recv_ws = ws_clone.clone();
                    // Every path back here may have moved the deadline: an
                    // accepted frame, a matching ACK, a sent heartbeat or a
                    // restored primary. Re-arm only when it changed.
                    let outstanding = pending_heartbeat_id.is_some();
                    let heartbeat_deadline =
                        heartbeat::deadline(last_bvlc_received, outstanding, heartbeat_ms);
                    if heartbeat_sleep.deadline() != heartbeat_deadline {
                        heartbeat_sleep.as_mut().reset(heartbeat_deadline);
                    }
                    // While `stop` waits for its Disconnect-ACK, no heartbeat
                    // goes out and none can time out (#2520).
                    let disconnecting =
                        *connection_states.borrow() == ScConnectionState::Disconnecting;
                    tokio::select! {
                        Some(npdu) = direct_intake.recv() => {
                            // Direct merge shares the hub queue: re-admit under
                            // the direct-path key so neither path starves the other.
                            npdu_admission.admit_merged_direct(&npdu_tx, npdu);
                        }
                        data = recv_ws.recv() => {
                            match data {
                                Ok(data) => {
                                    if data.len() > conn.lock().await.max_bvlc_length as usize {
                                        if malformed_diag.should_emit_now() {
                                            let suppressed = malformed_diag.take_suppressed();
                                            if suppressed > 0 {
                                                warn!("BACnet/SC frame exceeds local Max-BVLC-Length, dropping (suppressed {suppressed} similar diagnostics)");
                                            } else {
                                                warn!("BACnet/SC frame exceeds local Max-BVLC-Length, dropping");
                                            }
                                        }
                                        continue;
                                    }
                                    let msg = match decode_sc_message(&data) {
                                        Ok(m) => m,
                                        Err(e) if heartbeat::is_bvlc_result_wire(&data) => {
                                            if malformed_diag.should_emit_now() {
                                                let suppressed = malformed_diag.take_suppressed();
                                                if suppressed > 0 {
                                                    warn!("Malformed wire-level BACnet/SC BVLC-Result: {e} (suppressed {suppressed} similar diagnostics)");
                                                } else {
                                                    warn!("Malformed wire-level BACnet/SC BVLC-Result: {e}");
                                                }
                                            }
                                            // The answer to this node's own Disconnect-Request
                                            // ends the task, as a sound one does (#3160).
                                            if observer.lose_to_malformed_result(&conn, &state_tx).await { break 'transport; }
                                            // The hub's fault: a close with no status (#2520).
                                            if !keeps(active_hub) {
                                                close_within_grace(&*ws_clone, None).await;
                                            }
                                            break;
                                        }
                                        Err(e) => {
                                            if malformed_diag.should_emit_now() {
                                                let suppressed = malformed_diag.take_suppressed();
                                                if suppressed > 0 {
                                                    warn!("BACnet/SC decode error: {} (suppressed {suppressed} similar diagnostics)", e);
                                                } else {
                                                    warn!("BACnet/SC decode error: {}", e);
                                                }
                                            }
                                            continue;
                                        }
                                    };

                                    let budget = rejection::RejectionBudget::new(
                                        last_bvlc_received, heartbeat_timeout_ms,
                                    );
                                    match async {
                                        if rejection::reject(&msg, &data, &*ws_clone, budget).await? {
                                            return Ok(true);
                                        }
                                        address_resolution::maybe_answer(
                                            &msg, &conn, &*ws_clone, &advertised_payload,
                                            &direct_intake, !npdu_tx.is_closed(), budget,
                                        ).await
                                    }.await {
                                        Ok(true) => continue,
                                        Ok(false) => {},
                                        Err(rejection::RejectionExpired) => {
                                            warn!("BACnet/SC rejection NAK exhausted heartbeat budget — retiring socket");
                                            if !recovery::retire(&ws_clone, &mut primary_ws, &conn, &state_tx, &restore_disconnect_task).await { continue; }
                                            current_reusable = false;
                                            observer.disconnected(Cause::RejectionExpired);
                                            break;
                                        }
                                    }

                                    if msg.function == ScFunction::HeartbeatAck {
                                        if heartbeat::ack_matches_outstanding(&msg, pending_heartbeat_id) {
                                            last_bvlc_received = tokio::time::Instant::now();
                                            pending_heartbeat_id = None;
                                            observer.heartbeat_acked();
                                        } else if malformed_diag.should_emit_now() {
                                            let suppressed = malformed_diag.take_suppressed();
                                            if suppressed > 0 {
                                                warn!("BACnet/SC ignored unexpected Heartbeat-ACK (suppressed {suppressed} similar diagnostics)");
                                            } else {
                                                warn!("BACnet/SC ignored unexpected Heartbeat-ACK");
                                            }
                                        }
                                        continue;
                                    }

                                    // Local admission policy: rejected frames do not
                                    // refresh activity or retire an outstanding probe.
                                    last_bvlc_received = tokio::time::Instant::now();
                                    pending_heartbeat_id = None;
                                    observer.activity();

                                    // Handle Heartbeat-Request with Heartbeat-ACK
                                    if msg.function == ScFunction::HeartbeatRequest {
                                        let ack = {
                                            let c = conn.lock().await;
                                            c.build_heartbeat_ack(msg.message_id)
                                        };
                                        let mut buf = BytesMut::new();
                                        encode_sc_message(&mut buf, &ack);
                                        if let Err(e) = ws_clone.send(buf.freeze()).await {
                                            warn!("BACnet/SC heartbeat ack send error: {}", e);
                                        }
                                        continue;
                                    }

                                    // Handle NPDU — lock, extract results, drop before awaiting
                                    // An accepted Advertisement-Solicitation also queues one
                                    // solicited Advertisement here (AB.3.2): fresh message
                                    // ID, request-addressed, rate-gated. The build stays
                                    // under the connection lock with the state check so
                                    // the status byte and the ID cannot race a reconnect.
                                    let solicited_destination =
                                        advertisement::solicited_advertisement_destination(&msg);
                                    let solicitation_now = Instant::now();
                                    let solicited_due = solicited_destination.is_some()
                                        && last_solicited_advertisement.is_none_or(|sent| {
                                            solicitation_now.duration_since(sent)
                                                >= advertisement::SOLICITED_ADVERTISEMENT_MIN_INTERVAL
                                        });
                                    let (
                                        npdu_result,
                                        disconnect_ack,
                                        fatal_result,
                                        state_change,
                                        solicited_advertisement,
                                        answered_own_disconnect,
                                    ) = {
                                        let mut c = conn.lock().await;
                                        let before_state = c.state;
                                        let npdu = c.handle_received(&msg);
                                        let ack = c.disconnect_ack_to_send.take();
                                        let after_state = c.state;
                                        let solicited = if solicited_due
                                            && after_state == ScConnectionState::Connected
                                        {
                                            solicited_destination.map(|destination| {
                                                let hub_status = match active_hub {
                                                    ScActiveHub::Primary => 1,
                                                    ScActiveHub::Failover => 2,
                                                };
                                                let accept_direct = !npdu_tx.is_closed()
                                                    && direct_intake.accepts_direct(&c);
                                                c.build_solicited_advertisement_with_direct(
                                                    destination,
                                                    hub_status,
                                                    accept_direct,
                                                )
                                            })
                                        } else {
                                            None
                                        };
                                        (
                                            npdu,
                                            ack,
                                            msg.function == ScFunction::Result
                                                && after_state == ScConnectionState::Disconnected,
                                            (after_state != before_state).then_some(after_state),
                                            solicited,
                                            // Only `stop` enters Disconnecting.
                                            before_state == ScConnectionState::Disconnecting
                                                && after_state == ScConnectionState::Disconnected,
                                        )
                                    };
                                    if let Some(state) = state_change {
                                        state_tx.send_replace(state);
                                        if state == ScConnectionState::Disconnected {
                                            observer.disconnected_by(&msg);
                                        }
                                    }

                                    // Best-effort solicited reply (Heartbeat-ACK precedent:
                                    // no rejection budget — the rate gate above is the
                                    // storm protection). The timestamp is claimed at the
                                    // send decision so a slow socket cannot re-arm the
                                    // gate into a burst.
                                    if let Some(reply) = solicited_advertisement {
                                        last_solicited_advertisement = Some(solicitation_now);
                                        let mut reply_buf = BytesMut::new();
                                        encode_sc_message(&mut reply_buf, &reply);
                                        if let Err(e) = ws_clone.send(reply_buf.freeze()).await {
                                            warn!(
                                                "BACnet/SC solicited advertisement send error: {}",
                                                e
                                            );
                                        }
                                    }

                                    if let Some(direct) = &direct {
                                        direct.fulfill_from_hub_message(&msg);
                                    }

                                    if let Some((npdu, source_vmac)) = npdu_result {
                                        // Verified relayed origin: hub TLS authenticated AND
                                        // originating VMAC passed source_admission (present,
                                        // non-reserved) inside handle_received. The hub peer
                                        // itself is never the leaf origin.
                                        npdu_admission.admit_hub_relayed(
                                            &npdu_tx,
                                            &msg,
                                            npdu,
                                            source_vmac,
                                        );
                                    }

                                    // After handle_received, check for pending DisconnectAck
                                    if let Some(ack) = disconnect_ack {
                                        let mut ack_buf = BytesMut::new();
                                        encode_sc_message(&mut ack_buf, &ack);
                                        if let Err(e) = ws_clone.send(ack_buf.freeze()).await {
                                            warn!("BACnet/SC disconnect ack send error: {}", e);
                                        }
                                        // Answered, the node closes (AB.6.2.2, #2520),
                                        // unless recovery retries on this socket: a hub
                                        // may keep it open for that (sc_peer_info tests it).
                                        if !keeps(active_hub) {
                                            close_within_grace(&*ws_clone, Some(CLOSE_NORMAL)).await;
                                        }
                                    }

                                    // The ACK (or NAK) to this node's own Disconnect-Request:
                                    // `stop` closes and ends the task, so no recovery (#2520).
                                    if answered_own_disconnect {
                                        debug!("BACnet/SC Disconnect-Request answered; leaving the transport loop");
                                        break 'transport;
                                    }
                                    if fatal_result {
                                        warn!("BACnet/SC fatal BVLC-Result received; closing transport loop");
                                        // Refused: an orderly end, 1000 (#2520).
                                        if !keeps(active_hub) {
                                            close_within_grace(&*ws_clone, Some(CLOSE_NORMAL)).await;
                                        }
                                        break;
                                    }
                                }
                                Err(e) => {
                                    // A hub that closes rather than answering this
                                    // node's Disconnect-Request still ends it here,
                                    // and a close after the link is down is no news.
                                    let state = conn.lock().await.state;
                                    let cause = if state == ScConnectionState::Disconnecting { Cause::LocalClose } else { Cause::from_error(&e) };
                                    if state == ScConnectionState::Connected { warn!("BACnet/SC recv error: {}", e) } else { debug!("BACnet/SC recv error once disconnecting: {}", e) }
                                    observer.lose(&conn, &state_tx, cause).await;
                                    if state == ScConnectionState::Disconnecting {
                                        break 'transport;
                                    }
                                    break;
                                }
                            }
                        }
                        // An activation changed the TLS configuration: give up the
                        // connection made under the old one, and dial again (#2852).
                        // A stop that began since the guard was read wins: the
                        // retire finds it under the connection's lock.
                        Some(()) = port_status::swept(&mut sweeps), if !disconnecting => {
                            if !recovery::retire(&ws_clone, &mut primary_ws, &conn, &state_tx, &restore_disconnect_task).await { continue; }
                            current_reusable = false;
                            observer.disconnected(Cause::LocalClose);
                            close_within_grace(&*ws_clone, Some(CLOSE_NORMAL)).await;
                            break;
                        }
                        _ = connection_states.changed() => {
                            if *connection_states.borrow_and_update() != ScConnectionState::Connected {
                                primary_attempt = None;
                            }
                        }
                        // Restore needs something to try: the primary
                        // connector, or the kept primary socket.
                        _ = primary_restore_interval.tick(), if restore_enabled && active_hub == ScActiveHub::Failover && primary_attempt.is_none() && (primary_connector.is_some() || primary_ws.is_some()) => {
                            let c = conn.lock().await;
                            if c.state != ScConnectionState::Connected || !c.connect_retry_allowed {
                                continue;
                            }
                            primary_attempt = Some(Box::pin(failover::prepare_primary_restore(
                                primary_ws.clone(), primary_connector.clone(),
                                c.connect_probe(), connect_timeout_ms,
                            )));
                        }
                        candidate = async { primary_attempt.as_mut().unwrap().await }, if primary_attempt.is_some() => {
                            primary_attempt = None;
                            match failover::publish_primary_restore(
                                &PrimaryRestoreContext {
                                    active_ws: &active_ws,
                                    conn: &conn,
                                    restore_disconnect_task: &restore_disconnect_task,
                                    state_tx: &state_tx,
                                    connect_timeout_ms,
                                    disconnect_wait,
                                    hub_limits: &hub_limits,
                                    observer: &observer,
                                },
                                &ws_clone,
                                candidate,
                            ).await {
                                Ok(Some(restored_ws)) => {
                                    ws_clone = restored_ws;
                                    active_hub = ScActiveHub::Primary;
                                    last_bvlc_received = tokio::time::Instant::now();
                                    pending_heartbeat_id = None;
                                    info!("SC restored primary hub while failover was active");
                                }
                                Ok(None) => {}
                                Err(e) => {
                                    debug!(%e, "SC primary restore attempt failed while failover active");
                                    observer.primary_restore_failed(&e);
                                }
                            }
                            // A full interval follows completion, however
                            // long its dial/handshake took (#1555).
                            primary_restore_interval.reset();
                        }
                        _ = &mut heartbeat_sleep, if !disconnecting => {
                            if *connection_states.borrow() == ScConnectionState::Disconnecting {
                                continue;
                            }
                            if pending_heartbeat_id.is_some() {
                                // A stop that began since the check above wins.
                                if !recovery::give_up(&conn, &state_tx).await { continue; }
                                warn!("BACnet/SC heartbeat timeout — disconnecting");
                                observer.disconnected(Cause::HeartbeatTimeout);
                                // The hub stopped answering: a close with no status (#2520).
                                if !keeps(active_hub) {
                                    close_within_grace(&*ws_clone, None).await;
                                }
                                break;
                            }
                            let heartbeat_message_id = match heartbeat::send_request(&conn, &*ws_clone).await {
                                Ok(id) => id,
                                Err(e) => {
                                    warn!("BACnet/SC heartbeat send error: {}", e);
                                    observer.lose(&conn, &state_tx, Cause::from_error(&e)).await;
                                    break;
                                }
                            };
                            pending_heartbeat_id = Some(heartbeat_message_id);
                            observer.heartbeat_sent();
                        }
                    }
                }

                // Cancel before recovery can replace the active socket.
                drop(primary_attempt);
                // After recv loop exits (ws closed/error) — attempt reconnection
                let Some(config) = &reconnect_config else {
                    break 'transport;
                };

                let mut recovery = recovery::Recovery {
                    config,
                    diagnostic_throttle: &mut reconnect_diag,
                    primary_connector: &primary_connector,
                    failover_connector: &failover_connector,
                    failover_ws: &mut failover_ws,
                    primary_ws: &mut primary_ws,
                    conn: &conn,
                    active_ws: &active_ws,
                    state_tx: &state_tx,
                    connect_timeout_ms,
                    hub_limits: &hub_limits,
                    observer: &observer,
                };
                let Some((ws, hub)) = recovery
                    .reconnect(&ws_clone, active_hub, current_reusable)
                    .await
                else {
                    break 'transport;
                };
                (ws_clone, active_hub) = (ws, hub);
                // The link runs again: a stop that closed it and was then
                // cancelled, as within its close grace, no longer marks it
                // closed on purpose, so a later failure reads as one. Only
                // while no stop is under way or done (#3173).
                stop_gate.reopened();
                // Restore ticks are off while the primary is active and
                // wait out a reconnect. Restarting them here puts the first
                // attempt after reaching the failover hub one interval
                // away, not due at once (#1555).
                primary_restore_interval.reset();
            }
        });

        *self.recv_task.get_mut_locked() = Some(task);
        self.stop_gate.open();
        Ok(npdu_rx)
    }

    /// Stop through a shared reference (#2617): the hub hears a
    /// Disconnect-Request and a close, within the stop's budget, the direct
    /// links end, the receive task is joined, and the hub socket is taken
    /// out, after which every send fails with
    /// [`crate::port::stopped_for_good`]'s error. The transport does not
    /// start again.
    async fn stop(&self) -> Result<(), Error> {
        let Some(stopping) = self.stop_gate.enter().await else {
            return Ok(());
        };
        let stopped = self.stop_owned().await;
        stopping.finish();
        stopped
    }

    /// Abort through `&self` (#2617), as `ScTransport::abort_and_release`
    /// describes. Unlike `stop()`, abort (and drop) cannot join the receive
    /// task, so a reconnect finishing on another worker may still report
    /// `Connected` after the `LocalClose` this sends.
    fn abort(&self) {
        self.abort_and_release();
    }

    /// A stop has sent the hub its Disconnect-Request or closed the link,
    /// or an abort come, since the start (#3160).
    fn closed_on_purpose(&self) -> bool {
        self.stop_gate.closed_on_purpose()
    }

    async fn send_unicast(&self, npdu: &[u8], mac: &[u8]) -> Result<(), Error> {
        self.send_unicast_inner(npdu, mac, &[]).await
    }

    async fn send_unicast_with_data_attributes(
        &self,
        npdu: &[u8],
        mac: &[u8],
        data_attributes: &[DataAttribute],
    ) -> Result<(), Error> {
        self.send_unicast_inner(npdu, mac, data_attributes).await
    }

    async fn send_broadcast(&self, npdu: &[u8]) -> Result<(), Error> {
        self.send_unicast(npdu, &BROADCAST_VMAC).await
    }

    async fn send_broadcast_with_data_attributes(
        &self,
        npdu: &[u8],
        data_attributes: &[DataAttribute],
    ) -> Result<(), Error> {
        self.send_unicast_inner(npdu, &BROADCAST_VMAC, data_attributes)
            .await
    }

    fn local_receive_apdu_capacity(&self) -> u16 {
        Self::LOCAL_RECEIVE_APDU_CAPACITY
    }

    fn local_mac(&self) -> &[u8] {
        // We need a reference with 'static-ish lifetime; store VMAC in struct
        // Since local_vmac is stored in the struct, we can reference it.
        // But local_mac returns &[u8] — we need the slice to outlive `self`.
        // Use a trick: reference the stored array.
        &self.local_vmac
    }

    fn egress_apdu_limit(&self) -> u16 {
        self.hub_limits.apdu()
    }

    /// Once started, what the hub connection carries: the hub's
    /// Max-NPDU-Length, within its Max-BVLC-Length less the encapsulation,
    /// both ways. Before start, the default.
    fn max_npdu(&self) -> NpduLimits {
        self.hub_npdu_limits()
    }

    /// The hub connection's NPDU limit, published whenever a hub
    /// connection is established and the limit changed: the first one, a
    /// failover to the other hub, a reconnect or a primary restore.
    fn max_npdu_changes(&self) -> Option<watch::Receiver<NpduLimits>> {
        Some(self.hub_limits.npdu_changes())
    }

    /// One more each time recovery connects to a hub after losing the
    /// connection: a reconnect or a failover, not a primary restore.
    fn link_returns(&self) -> Option<watch::Receiver<u64>> {
        Some(self.hub_limits.returns())
    }

    fn is_broadcast_mac(&self, mac: &[u8]) -> bool {
        mac == BROADCAST_VMAC
    }

    fn group_destinations(&self) -> crate::port::GroupDestinations {
        crate::port::GroupDestinations::new(|mac| mac == BROADCAST_VMAC)
    }
}

#[cfg(test)]
mod data_attribute_tests;
#[cfg(test)]
mod port_status_tests;

#[cfg(test)]
mod heartbeat_validation_tests;

#[cfg(test)]
mod heartbeat_deadline_tests;

#[cfg(test)]
mod disconnect_validation_tests;

#[cfg(test)]
mod drop_tests;

#[cfg(test)]
mod max_apdu_tests;

#[cfg(test)]
mod receive_state_tests;

#[cfg(test)]
mod result_tests;

#[cfg(test)]
mod state_watch_tests;

#[cfg(test)]
mod source_admission_tests;

#[cfg(test)]
mod empty_npdu_tests;

#[cfg(test)]
mod proprietary_tests;

#[cfg(test)]
mod unknown_function_tests;

#[cfg(test)]
mod address_resolution_tests;

#[cfg(test)]
mod direct_discovery_tests;

#[cfg(test)]
mod direct_handshake_tests;

#[cfg(test)]
mod direct_pool_tests;

#[cfg(test)]
mod advertisement_tests;

#[cfg(test)]
mod primary_restore_tests;

#[cfg(test)]
mod redial_tests;

#[cfg(test)]
mod restore_progress_tests;

#[cfg(test)]
mod rejection_deadline_tests;

#[cfg(test)]
mod reconnect_validation_tests;

#[cfg(test)]
mod rb11_npdu_fairness_tests;

#[cfg(test)]
mod test_waits;

#[cfg(test)]
mod close_test_support;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod transport_lifecycle_tests;
