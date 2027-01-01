//! BACnet/SC primary/failover hub switching helpers.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use bacnet_types::error::Error;
use bacnet_types::sync::MutexExt;
use bytes::BytesMut;
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, Interval, MissedTickBehavior};
use tracing::warn;

use crate::sc_frame::{ScFunction, ScMessage, encode_sc_message};

use super::{
    HubLimits, ScActiveHub, ScConnection, ScConnectionState, ScTransport, TappedSocket,
    WebSocketConnector, WebSocketPort,
    connector::{dial_connector, dial_failover_ws},
    handshake::{close_failed_connect, perform_handshake},
    observability::ScObserver,
};

/// What `start` hands its first Connect exchange.
pub(super) struct FirstSockets<'a, W> {
    pub(super) primary: &'a Arc<TappedSocket<W>>,
    pub(super) failover: &'a mut Option<Arc<TappedSocket<W>>>,
    pub(super) failover_connector: &'a Option<WebSocketConnector<TappedSocket<W>>>,
    pub(super) conn: &'a Arc<Mutex<ScConnection>>,
    pub(super) state_tx: &'a watch::Sender<ScConnectionState>,
    pub(super) observer: &'a ScObserver,
}

/// Puts the link back as it was before the start unless the first connect
/// succeeded: when the start fails, and when it is dropped part way (#3027).
/// The state reads Disconnected, the link has no hub and no settings, and
/// the events stay sent.
struct Unstarted<'a> {
    state_tx: &'a watch::Sender<ScConnectionState>,
    observer: &'a ScObserver,
    connected: bool,
}

impl Drop for Unstarted<'_> {
    fn drop(&mut self) {
        if self.connected {
            return;
        }
        self.observer.start_failed();
        self.state_tx.send_if_modified(|state| {
            let was = std::mem::replace(state, ScConnectionState::Disconnected);
            was != ScConnectionState::Disconnected
        });
    }
}

impl<W: WebSocketPort> ScTransport<W> {
    /// The first Connect exchange, and once it succeeds, the transport's
    /// VMAC, hub limits and link status taken from it. Returns the connected
    /// socket and its hub, or the initial hub's error.
    ///
    /// A start that gives up, or is dropped before this returns, keeps
    /// nothing of the attempt: the transport's VMAC and its link status read
    /// as before it, though the events stay sent (#3027). Nothing awaits
    /// after this returns, so a dropped start is caught here.
    pub(super) async fn first_connect(
        &mut self,
        sockets: FirstSockets<'_, W>,
    ) -> Result<(Arc<TappedSocket<W>>, ScActiveHub), Error> {
        let (conn, observer) = (sockets.conn, sockets.observer);
        let mut unstarted = Unstarted {
            state_tx: sockets.state_tx,
            observer,
            connected: false,
        };
        let (ws, hub) = self.connect_either_hub(sockets).await?;
        let c = conn.lock().await;
        self.local_vmac = c.local_vmac;
        self.hub_limits.publish(&c);
        observer.connected(hub, c.hub_vmac, c.local_vmac, ws.link_tls());
        unstarted.connected = true;
        Ok((ws, hub))
    }

    /// The Connect exchange on the initial hub's socket and, when that fails
    /// and the failover hub may be tried, on the failover hub.
    ///
    /// A socket whose Connect exchange failed and that the transport gives
    /// up gets the close for how it failed (#2520, `close_failed_connect`).
    /// The primary socket stays open after a failover only when a primary
    /// restore would try the Connect-Request on it again, which it does with
    /// reconnect on and no primary connector.
    async fn connect_either_hub(
        &mut self,
        sockets: FirstSockets<'_, W>,
    ) -> Result<(Arc<TappedSocket<W>>, ScActiveHub), Error> {
        let FirstSockets {
            primary,
            failover,
            failover_connector,
            conn,
            state_tx,
            observer,
        } = sockets;
        let timeout = self.connect_timeout_ms;
        let primary_err = match perform_handshake(&**primary, conn, Some(state_tx), timeout).await {
            Ok(()) => return Ok((primary.clone(), self.initial_hub)),
            Err(error) => error,
        };
        observer.connect_failed(self.initial_hub, &primary_err);
        let failover = if self.initial_hub == ScActiveHub::Failover
            || !conn.lock().await.connect_retry_allowed
        {
            None
        } else {
            dial_failover_ws(failover_connector, failover, timeout).await
        };
        let Some(failover) = failover else {
            close_failed_connect(&**primary, &primary_err).await;
            return Err(primary_err);
        };
        tracing::debug!("BACnet/SC primary connect failed, attempting failover");
        observer.failover_engaged();
        // Reset connection state for the retry.
        {
            let mut c = conn.lock().await;
            c.reset_for_connect_retry();
            state_tx.send_replace(c.state);
        }
        match perform_handshake(&*failover, conn, Some(state_tx), timeout).await {
            Ok(()) => {
                let reconnect = self.reconnect_config.is_some();
                let connectors =
                    [&self.primary_connector, &self.failover_connector].map(Option::is_some);
                if !super::recovery::retries_lost_socket(
                    reconnect,
                    ScActiveHub::Primary,
                    connectors,
                ) {
                    close_failed_connect(&**primary, &primary_err).await;
                }
                Ok((failover, ScActiveHub::Failover))
            }
            Err(error) => {
                observer.connect_failed(ScActiveHub::Failover, &error);
                close_failed_connect(&*failover, &error).await;
                close_failed_connect(&**primary, &primary_err).await;
                Err(primary_err)
            }
        }
    }
}

/// The cadence of primary-restore attempts while the failover hub is active,
/// first due one `period` from now (#1555).
///
/// The receive loop resets it after every attempt and after every reconnect,
/// so an attempt is always one `period` after the last attempt ended or the
/// connection came up. Without the resets, a tick the loop didn't take (a
/// dial that ran past the period, or time spent on the primary hub, when
/// restore ticks are off) would be due at once. `Delay` is a guard on top: a
/// tick that is late anyway brings one attempt, never a burst of them.
pub(super) fn restore_interval(period: Duration) -> Interval {
    let mut interval = tokio::time::interval_at(Instant::now() + period, period);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    interval
}

/// A candidate has no authority over the live connection. Its future is
/// owned by one receive-loop connection epoch and cancellation drops its I/O.
pub(super) struct PrimaryCandidate<W> {
    socket: Result<Arc<W>, Error>,
    connection: ScConnection,
    /// Dialled for this attempt, not the kept primary socket.
    fresh: bool,
}

pub(super) type PrimaryAttempt<W> = Pin<Box<dyn Future<Output = PrimaryCandidate<W>> + Send>>;

pub(super) async fn prepare_primary_restore<W: WebSocketPort>(
    primary_ws: Option<Arc<W>>,
    primary_connector: Option<WebSocketConnector<W>>,
    probe: ScConnection,
    connect_timeout_ms: u64,
) -> PrimaryCandidate<W> {
    let fresh = primary_connector.is_some();
    let socket = if let Some(connector) = primary_connector {
        dial_connector(&connector, connect_timeout_ms)
            .await
            .map(Arc::new)
    } else {
        primary_ws.ok_or(Error::invalid_config(
            "SC retired primary requires a fresh connector",
        ))
    };
    let probe = Arc::new(Mutex::new(probe));
    let socket = match socket {
        Ok(ws) => match perform_handshake(&*ws, &probe, None, connect_timeout_ms).await {
            Ok(()) => Ok(ws),
            Err(error) => {
                // A freshly dialled socket is given up; the kept primary
                // is tried again at the next restore tick (#2520).
                if fresh {
                    close_failed_connect(&*ws, &error).await;
                }
                Err(error)
            }
        },
        Err(e) => Err(e),
    };
    let connection = probe.lock().await.clone();
    PrimaryCandidate {
        socket,
        connection,
        fresh,
    }
}

/// Live publication belongs exclusively to the receive loop.
pub(super) struct PrimaryRestoreContext<'a, W> {
    pub(super) active_ws: &'a super::HubSlot<W>,
    pub(super) conn: &'a Arc<Mutex<ScConnection>>,
    pub(super) restore_disconnect_task: &'a Arc<StdMutex<Option<JoinHandle<()>>>>,
    pub(super) state_tx: &'a watch::Sender<ScConnectionState>,
    pub(super) connect_timeout_ms: u64,
    /// How long the Disconnect-Request to the failover hub waits for its
    /// answer (#2852).
    pub(super) disconnect_wait: Duration,
    pub(super) hub_limits: &'a HubLimits,
    pub(super) observer: &'a ScObserver,
}

pub(super) async fn publish_primary_restore<W: WebSocketPort>(
    ctx: &PrimaryRestoreContext<'_, W>,
    current_ws: &Arc<W>,
    candidate: PrimaryCandidate<W>,
) -> Result<Option<Arc<W>>, Error> {
    let mut current = ctx.active_ws.lock().await;
    let mut c = ctx.conn.lock().await;
    // Stop can seal the live state while a candidate is finishing. Never
    // publish its success or failed-probe retry metadata after that boundary.
    let still_current = current
        .as_ref()
        .is_some_and(|current| Arc::ptr_eq(current, current_ws));
    if c.state != ScConnectionState::Connected || !still_current {
        drop((c, current));
        // A connected candidate dialled for this attempt is given up: an
        // orderly end, 1000 (#2520). The kept primary stays open.
        if let (Ok(ws), true) = (&candidate.socket, candidate.fresh) {
            super::close_within_grace(&**ws, Some(super::CLOSE_NORMAL)).await;
        }
        return Ok(None);
    }
    let restored_ws = match candidate.socket {
        Ok(ws) => ws,
        Err(e) => {
            c.absorb_failed_probe(&candidate.connection);
            return Err(e);
        }
    };
    let disconnect_msg = c.clone().build_disconnect_request().ok();
    *c = candidate.connection;
    *current = Some(restored_ws.clone());
    ctx.hub_limits.publish(&c);
    ctx.state_tx.send_replace(c.state);
    let (hub_vmac, local_vmac) = (c.hub_vmac, c.local_vmac);
    drop(c);
    drop(current);
    ctx.observer.primary_restored();
    ctx.observer.connected(
        ScActiveHub::Primary,
        hub_vmac,
        local_vmac,
        restored_ws.link_tls(),
    );

    let disconnect_ws = current_ws.clone();
    let (timeout, ack_wait) = (ctx.connect_timeout_ms, ctx.disconnect_wait);
    let task = tokio::spawn(async move {
        send_disconnect_request(&*disconnect_ws, disconnect_msg, timeout, ack_wait).await;
    });
    if let Some(previous) = ctx.restore_disconnect_task.locked().replace(task) {
        previous.abort();
    }
    Ok(Some(restored_ws))
}

/// Leave the failover hub once the primary is back: a Disconnect-Request,
/// a wait of at most `ack_wait`, the disconnect wait, for its
/// Disconnect-ACK (or NAK), then a close with 1000, as the requester does in
/// Annex AB.6.2.2 (#2520). Nothing else reads this socket now. The
/// answering close is not awaited.
async fn send_disconnect_request<W: WebSocketPort>(
    ws: &W,
    disconnect_msg: Option<ScMessage>,
    timeout_ms: u64,
    ack_wait: Duration,
) {
    if let Some(msg) = disconnect_msg {
        let mut buf = BytesMut::new();
        encode_sc_message(&mut buf, &msg);
        match tokio::time::timeout(Duration::from_millis(timeout_ms), ws.send(buf.freeze())).await {
            Ok(Ok(())) if ws.awaits_disconnect_ack() => {
                let _ = tokio::time::timeout(ack_wait, disconnect_answered(ws)).await;
            }
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                warn!(%e, "BACnet/SC failover disconnect request failed during primary restore");
            }
            Err(_) => {
                warn!("BACnet/SC failover disconnect request timed out during primary restore");
            }
        }
    }
    super::close_within_grace(ws, Some(super::CLOSE_NORMAL)).await;
}

/// Read until the peer answers a Disconnect-Request (an ACK, or a
/// BVLC-Result, a NAK) or the socket fails.
pub(super) async fn disconnect_answered<W: WebSocketPort>(ws: &W) {
    while let Ok(data) = ws.recv().await {
        let answer = crate::sc_frame::decode_sc_message(&data);
        if answer
            .is_ok_and(|m| matches!(m.function, ScFunction::DisconnectAck | ScFunction::Result))
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stop marks the connection Disconnecting before its best-effort send.
    /// A restore already ready in that window must not resurrect it, and a
    /// failed probe must not apply its VMAC/retry metadata to that connection.
    /// A connected candidate dialled for the attempt is closed with 1000;
    /// the kept primary is not (#2520).
    #[tokio::test]
    async fn primary_restore_completion_after_shutdown_cannot_publish() {
        use crate::sc::close_test_support::recorder;
        for (success, fresh, closes) in [
            (true, true, vec![Some(1000)]),
            (true, false, vec![]),
            (false, true, vec![]),
        ] {
            let (live, _hub) = recorder();
            let live = Arc::new(live);
            let active = Arc::new(Mutex::new(Some(live.clone())));
            let mut connection = ScConnection::new([1; 6], [1; 16]);
            connection.state = ScConnectionState::Connected;
            connection.hub_vmac = Some([0x20; 6]);
            connection.build_disconnect_request().unwrap();
            let conn = Arc::new(Mutex::new(connection));
            let (state, _) = watch::channel(ScConnectionState::Disconnecting);
            let disconnect = Arc::new(StdMutex::new(None));
            let limits = HubLimits::new();
            let mut probe = ScConnection::new([2; 6], [1; 16]);
            probe.state = ScConnectionState::Connected;
            probe.hub_vmac = Some([0x10; 6]);
            probe.connect_retry_allowed = false;
            let (candidate, candidate_probe) = recorder();
            let candidate = PrimaryCandidate {
                socket: if success {
                    Ok(Arc::new(candidate))
                } else {
                    Err(Error::Transport(std::io::Error::other("refused probe")))
                },
                connection: probe,
                fresh,
            };
            let result = publish_primary_restore(
                &PrimaryRestoreContext {
                    active_ws: &active,
                    conn: &conn,
                    restore_disconnect_task: &disconnect,
                    state_tx: &state,
                    connect_timeout_ms: 500,
                    disconnect_wait: crate::sc::CLOSE_GRACE,
                    hub_limits: &limits,
                    observer: &ScObserver::new(),
                },
                &live,
                candidate,
            )
            .await
            .unwrap();
            assert!(result.is_none());
            let c = conn.lock().await;
            assert_eq!(c.state, ScConnectionState::Disconnecting);
            assert_eq!(c.local_vmac, [1; 6]);
            assert_eq!(c.hub_vmac, Some([0x20; 6]));
            assert!(c.connect_retry_allowed);
            assert!(Arc::ptr_eq(active.lock().await.as_ref().unwrap(), &live));
            assert_eq!(*state.borrow(), ScConnectionState::Disconnecting);
            assert_eq!(limits.apdu(), super::super::DEFAULT_MAX_APDU_LENGTH);
            assert_eq!(
                *limits.npdu_changes().borrow(),
                bacnet_npdu::NpduLimits::STANDARD
            );
            assert!(disconnect.lock().unwrap().is_none());
            assert_eq!(candidate_probe.closes(), closes, "{success} {fresh}");
        }
    }
}
