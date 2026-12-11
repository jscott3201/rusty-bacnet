//! Connection acceptance and WebSocket upgrade loop for the BACnet/SC hub.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::time::Instant;

use futures_util::StreamExt;
use tokio::sync::Mutex;
use tracing::{debug, warn};

use crate::sc::failed_requests::RequestFailure;
use crate::sc_frame::{BACNET_SC_HUB_SUBPROTOCOL, Vmac};
use crate::sc_tls::boxed;
use crate::sc_tls::pending_handshakes::{PendingRefusal, PendingSlot};

use super::admission::AdmissionRuntime;
use super::context::{HubConnectionContext, HubListener, PeerConnection};
use super::heartbeat;
use super::helpers::{
    offers_websocket_subprotocol, upgrade_refused, websocket_subprotocol_error_response,
};
use super::{Clients, DeviceUuid, handle_client};

// ---------------------------------------------------------------------------
// Accept loop
// ---------------------------------------------------------------------------

pub(super) async fn accept_loop_with_counter(
    bound: HubListener,
    hub: (Vmac, DeviceUuid),
    clients: Clients,
    active_connections: Arc<AtomicUsize>,
    tasks: super::tasks::Tasks,
    admission: Arc<super::admission::AdmissionRuntime>,
) {
    let _abort_on_exit = tasks.abort_on_exit();
    let HubListener {
        listener,
        tls_acceptor,
        timeouts,
    } = bound;
    let mut shutdown = tasks.subscribe();
    // All active accepted connections count, including established clients.
    // The total is the configured sum (defaults 256 + 256 = 512); the
    // handshake bound below counts unregistered connections only.
    let limits = admission.limits;
    let total_active = limits.total_active();

    // Heartbeat sweep: periodically check for idle clients and send HeartbeatRequest.
    // Existing hub-originated liveness probe is a local extension. It does not
    // implement or replace the initiating node's Annex AB.6.3 keepalive duty.
    // Exits cooperatively on shutdown so a graceful drain can complete without
    // aborting this sleep; forceful drain still aborts if needed.
    let timing = tasks.timing;
    {
        let clients_for_hb = clients.clone();
        #[cfg(test)]
        let scans = tasks.probe_scans.clone();
        #[cfg(test)]
        let sweeps = tasks.probe_sweeps.clone();
        let mut hb_shutdown = tasks.subscribe();
        let next_msg_id = std::sync::atomic::AtomicU16::new(0x8000); // hub message IDs start high
        tasks.spawner().spawn(async move {
            let mut interval = tokio::time::interval(timing.policy.scan_interval());
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                if *hb_shutdown.borrow() {
                    break;
                }
                tokio::select! {
                    _ = hb_shutdown.changed() => {}
                    _ = interval.tick() => {
                        #[cfg(test)]
                        scans.fetch_add(1, Ordering::Release);
                        heartbeat::sweep(&clients_for_hb, &next_msg_id, &heartbeat::SocketIo(timing)).await;
                        #[cfg(test)]
                        sweeps.fetch_add(1, Ordering::Release);
                    }
                }
            }
        });
    }

    loop {
        let accepted = tokio::select! {
            biased;
            _ = shutdown.wait_for(|requested| *requested) => break,
            _ = tasks.reap() => continue,
            accepted = listener.accept() => accepted,
        };
        let (tcp_stream, peer_addr) = match accepted {
            Ok(v) => v,
            Err(e) => {
                warn!("Hub accept error: {e}");
                continue;
            }
        };

        // Three caps, in order: unregistered connections from this source
        // (#2914), once half the handshake slots are held, so a refused
        // source holds nothing; all active accepted connections; and all
        // unregistered connections. Established clients keep their slots,
        // so only handshakes count against the first and last. No check
        // reads the client registry: this loop never waits on its lock.
        // Only this loop takes slots, so the counts it reads can only fall
        // before it acts on them. The local address tells an on-link IPv6
        // peer from an off-link one.
        let local = tcp_stream.local_addr().ok().map(|local| local.ip());
        let admitted = admission.pending.admit((peer_addr, local), || {
            (active_connections.load(Ordering::Relaxed) < total_active).then_some(())
        });
        let pending = match admitted {
            Ok((pending, ())) => pending,
            Err(refusal) => {
                refuse(&clients, &admission, refusal, peer_addr);
                drop(tcp_stream);
                continue;
            }
        };
        let admission_permit =
            Admission::new(active_connections.clone(), timeouts.tls()).holding(pending);
        crate::sc_tls::disable_nagle(&tcp_stream);

        debug!("Hub: new TCP connection from {peer_addr}");

        let acceptor = tls_acceptor.clone();
        let clients = clients.clone();
        let context = HubConnectionContext {
            hub,
            clients,
            admission: admission.clone(),
            graceful: tasks.graceful_ctx(),
            timing,
        };

        // Task locals are not inherited by spawn. Explicitly scope every
        // connection to this hub's one aggregate budget; no new worker/lifetime.
        tasks
            .spawner()
            .spawn(super::broadcast_rate::HUB_BUDGET.scope(
                tasks.broadcast.clone(),
                serve_connection(
                    tcp_stream,
                    peer_addr,
                    acceptor,
                    context,
                    timeouts,
                    admission_permit,
                ),
            ));
    }
    drop(listener);
    if tasks.graceful_kind() {
        let overall = tasks.graceful_ctx().timeouts().overall();
        let completed = tasks.drain_gracefully(overall).await;
        let outcome = if completed && !tasks.graceful_failed() {
            super::graceful::ScHubShutdownOutcome::Graceful
        } else {
            super::graceful::ScHubShutdownOutcome::Forced
        };
        tasks.set_outcome(outcome);
    } else {
        tasks.drain().await;
        tasks.set_outcome(super::graceful::ScHubShutdownOutcome::Forced);
    }
    // Cancellation skips per-client tail cleanup. No owned mutator remains.
    let mut map = clients.lock().await;
    // One pass over the port's records, then the tokens have nothing to do.
    clients.port.end_all();
    map.clear();
}

/// Count and warn about one connection refused at accept.
fn refuse(
    clients: &Clients,
    admission: &AdmissionRuntime,
    refusal: PendingRefusal,
    peer: SocketAddr,
) {
    let limits = admission.limits;
    let (counter, cap, limit) = match refusal {
        PendingRefusal::Source => (
            &clients.outcomes.source_handshake_accept_drops,
            "max handshakes from one source while busy",
            limits.max_handshakes_per_source,
        ),
        PendingRefusal::Total => (
            &clients.outcomes.total_active_accept_drops,
            "max active connections",
            limits.total_active(),
        ),
        PendingRefusal::Pending => (
            &clients.outcomes.handshake_accept_drops,
            "max handshakes",
            limits.max_handshakes,
        ),
    };
    super::outcomes::increment(counter);
    (clients.port).request_failed(peer, None, RequestFailure::AT_CAPACITY);
    crate::warn_throttled!(
        admission.connection_warning,
        "Hub: rejecting connection from {peer} — {cap} ({limit}) reached"
    );
}

/// Owned from admission through the entire accepted task, even before first poll.
pub(super) struct Admission {
    counter: Arc<AtomicUsize>,
    tls_deadline: Instant,
    /// The connection's place among unregistered ones (#2914), moved to its
    /// Connect-Request deadline, which gives it back at registration.
    pending: Option<PendingSlot>,
}

impl Admission {
    pub(super) fn new(counter: Arc<AtomicUsize>, tls: std::time::Duration) -> Self {
        let tls_deadline = Instant::now() + tls;
        counter.fetch_add(1, Ordering::Relaxed);
        Self {
            counter,
            tls_deadline,
            pending: None,
        }
    }

    /// The same admission, holding `pending` until the connection registers
    /// or ends.
    pub(super) fn holding(mut self, pending: PendingSlot) -> Self {
        self.pending = Some(pending);
        self
    }
}

impl Drop for Admission {
    fn drop(&mut self) {
        // Release: whatever the connection counted before its slot is freed
        // is visible to a `status()` that sees the slot free (Acquire there).
        self.counter.fetch_sub(1, Ordering::Release);
    }
}

// Tungstenite fixes the callback ErrorResponse size.
//
// Each stage's future is boxed, once per connection: tokio-tungstenite's
// accept handshake takes about 100 KB of stack in a debug build, and unboxed,
// these futures added about 65 KB more to a connection task's stack (#953).
#[allow(clippy::result_large_err)]
pub(super) async fn serve_connection(
    tcp_stream: tokio::net::TcpStream,
    peer_addr: std::net::SocketAddr,
    acceptor: crate::sc_tls::server_accept::ServerAcceptor,
    ctx: HubConnectionContext,
    timeouts: super::ScHubHandshakeTimeouts,
    mut admission: Admission,
) {
    let clients = &ctx.clients;
    // Each failure below is kept for the port's failed-request row (#2852).
    let failed = |failure| clients.port.request_failed(peer_addr, None, failure);
    let tls_deadline = admission.tls_deadline;
    let policy = acceptor.local().key_exchange.policy;
    let authentication = acceptor.local().authentication;
    // TLS handshake. Under prefer-hybrid the acceptor reads the ClientHello
    // before it chooses a configuration; the deadline covers all of it.
    let (tls_stream, signature_scheme) =
        match boxed(|| super::deadlines::before(tls_deadline, acceptor.accept(tcp_stream))).await {
            Ok(Ok(accepted)) => accepted,
            Ok(Err((e, tcp_stream))) => {
                if crate::sc_tls::tls_failure::no_common_group(&e) {
                    // The ClientHello received offered no group the policy allows.
                    // Named by the policy, since the library's text names none.
                    super::outcomes::increment(&clients.outcomes.key_exchange_refusals);
                    let failure = crate::sc::ScKeyExchangeFailure::NoCommonGroup { policy };
                    crate::warn_throttled!(
                        ctx.admission.connection_warning,
                        "Hub refused the TLS handshake from {peer_addr}: {failure}"
                    );
                    failed(RequestFailure::TLS_KEY_EXCHANGE);
                } else if let Some(failure) = crate::sc_tls::authentication::refusal_of(
                    &e,
                    authentication,
                    crate::sc::ScTlsSide::Accepted,
                ) {
                    // A refusal the authentication policy made (#2872), or a
                    // client that offered no scheme the hub's key signs with.
                    super::outcomes::increment(&clients.outcomes.authentication_refusals);
                    crate::warn_throttled!(
                        ctx.admission.connection_warning,
                        "Hub refused the TLS handshake from {peer_addr}: {failure}"
                    );
                    failed(RequestFailure::TLS_AUTHENTICATION);
                } else if let Some(refusal) = crate::sc_tls::chain_limit::refusal(&e) {
                    // Over the peer chain limit (#2891): refused on the count,
                    // before the chain was verified.
                    super::outcomes::increment(&clients.outcomes.peer_chain_refusals);
                    crate::warn_throttled!(
                        ctx.admission.connection_warning,
                        "Hub refused the TLS handshake from {peer_addr}: {refusal}"
                    );
                    failed(RequestFailure::TLS_PEER_CHAIN);
                } else {
                    // The library's text can hold the client's certificate
                    // names, as the client wrote them (#2909).
                    crate::warn_throttled!(
                        ctx.admission.connection_warning,
                        "Hub TLS handshake failed for {peer_addr}: {}",
                        crate::peer_text::bounded(&e, crate::sc_tls::tls_failure::LIBRARY_CHARS)
                    );
                    let code = crate::sc_tls::tls_failure::accepted_code(&e);
                    failed(RequestFailure::tls(code));
                }
                if let Some(tcp_stream) = tcp_stream {
                    crate::tls_reject::close_after_alert(tcp_stream, tls_deadline).await;
                }
                return;
            }
            Err(()) => {
                super::outcomes::increment(&clients.outcomes.tls_timeouts);
                debug!("Hub TLS handshake deadline expired for {peer_addr}");
                return failed(RequestFailure::TLS_TIMEOUT);
            }
        };
    // The check behind the library's negotiation: no connection goes on
    // under a group outside the policy.
    let negotiated = crate::sc_tls::key_exchange::negotiated(tls_stream.get_ref().1);
    if let Err(failure) = crate::sc_tls::key_exchange::enforce(policy, negotiated) {
        super::outcomes::increment(&clients.outcomes.key_exchange_refusals);
        crate::warn_throttled!(
            ctx.admission.connection_warning,
            "Hub closed the connection from {peer_addr}: {failure}"
        );
        return failed(RequestFailure::TLS_KEY_EXCHANGE);
    }
    // The same for the authentication policy (#2872), resumed sessions
    // included.
    let peer_chain = tls_stream.get_ref().1.peer_certificates();
    if let Err(failure) = crate::sc_tls::authentication::enforce(authentication, peer_chain) {
        super::outcomes::increment(&clients.outcomes.authentication_refusals);
        crate::warn_throttled!(
            ctx.admission.connection_warning,
            "Hub closed the connection from {peer_addr}: {failure}"
        );
        return failed(RequestFailure::TLS_AUTHENTICATION);
    }
    let verified_leaf = super::certificate_bindings::VerifiedLeaf::from_verified_chain(
        tls_stream.get_ref().1.peer_certificates(),
    );
    // The report of this session: decoded and bounded, no certificate kept.
    let tls = Some(Arc::new(crate::sc_tls::session::capture(
        tls_stream.get_ref().1,
        crate::sc::ScTlsSide::Accepted,
        acceptor.local(),
        signature_scheme,
    )));

    // WebSocket upgrade — require and echo the BACnet/SC hub subprotocol.
    let upgrade_deadline = tokio::time::Instant::now() + timeouts.websocket_upgrade();
    #[cfg(test)]
    ctx.admission
        .upgrade_deadlines_armed
        .fetch_add(1, Ordering::Release);
    let ws_stream = match boxed(|| {
        super::deadlines::before(
            upgrade_deadline,
            tokio_tungstenite::accept_hdr_async_with_config(
                tls_stream,
                |request: &tokio_tungstenite::tungstenite::handshake::server::Request,
                 mut response: tokio_tungstenite::tungstenite::handshake::server::Response|
                 -> Result<
                    tokio_tungstenite::tungstenite::handshake::server::Response,
                    tokio_tungstenite::tungstenite::handshake::server::ErrorResponse,
                > {
                    if !offers_websocket_subprotocol(request, BACNET_SC_HUB_SUBPROTOCOL) {
                        return Err(websocket_subprotocol_error_response());
                    }
                    response.headers_mut().insert(
                        "Sec-WebSocket-Protocol",
                        BACNET_SC_HUB_SUBPROTOCOL.parse().unwrap(),
                    );
                    Ok(response)
                },
                Some(crate::sc_limits::websocket(
                    crate::sc_limits::DEFAULT_MAX_BVLC_LENGTH as usize,
                )),
            ),
        )
    })
    .await
    {
        Ok(Ok(ws)) => ws,
        Ok(Err(e)) => {
            if upgrade_refused(&e) {
                super::outcomes::increment(&clients.outcomes.websocket_upgrade_refusals);
            }
            crate::warn_throttled!(
                ctx.admission.connection_warning,
                "Hub WebSocket upgrade failed for {peer_addr}: {e}"
            );
            return failed(RequestFailure::UPGRADE_FAILED);
        }
        Err(()) => {
            super::outcomes::increment(&clients.outcomes.websocket_timeouts);
            debug!("Hub WebSocket upgrade deadline expired for {peer_addr}");
            return failed(RequestFailure::UPGRADE_TIMEOUT);
        }
    };

    let connect_deadline = tokio::time::Instant::now() + timeouts.connect_request();
    let (write, read) = ws_stream.split();
    let write = Arc::new(Mutex::new(write));

    // The deadline holds the pending slot from here: its commit gives it
    // back as the connection registers.
    let pending = admission.pending.take();
    boxed(|| {
        handle_client(
            PeerConnection {
                addr: peer_addr,
                read,
                write,
                verified_leaf,
                tls,
            },
            ctx,
            connect_deadline,
            pending,
        )
    })
    .await;
}
