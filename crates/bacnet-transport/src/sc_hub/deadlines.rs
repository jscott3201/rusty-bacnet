//! Absolute handshake waits. Expiry wins readiness ties.

use super::context::{HubConnectionContext, PeerConnection};
use super::*;
use std::future::Future;
use tokio::time::{Instant, sleep_until};

pub(super) struct ConnectDeadline {
    expires: Instant,
    committed: AtomicBool,
    committed_notify: Notify,
    /// The connection's place among unregistered ones (#2914): given back
    /// by the commit, or with the deadline when the connection ends first.
    pending: Option<crate::sc_tls::pending_handshakes::PendingSlot>,
    #[cfg(test)]
    pub(super) admission_started: AtomicBool,
    #[cfg(test)]
    pub(super) received: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    pub(super) close_started: AtomicBool,
}

impl ConnectDeadline {
    pub fn new(expires: Instant) -> Self {
        Self {
            expires,
            committed: AtomicBool::new(false),
            committed_notify: Notify::new(),
            pending: None,
            #[cfg(test)]
            admission_started: AtomicBool::new(false),
            #[cfg(test)]
            received: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            close_started: AtomicBool::new(false),
        }
    }

    /// The same deadline, holding the connection's pending slot.
    pub(super) fn holding(
        mut self,
        pending: Option<crate::sc_tls::pending_handshakes::PendingSlot>,
    ) -> Self {
        self.pending = pending;
        self
    }

    #[cfg(test)]
    pub(super) fn is_committed(&self) -> bool {
        self.committed.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(super) fn expires(&self) -> Instant {
        self.expires
    }

    /// Called only under the registry lock, before any irreversible mutation.
    /// A commit registers the connection in the same critical section, so it
    /// gives the pending slot back: the connection is no longer a handshake.
    pub fn commit(&self) -> bool {
        if Instant::now() >= self.expires {
            return false;
        }
        self.committed.store(true, Ordering::Release);
        self.committed_notify.notify_one();
        if let Some(pending) = &self.pending {
            pending.release();
        }
        true
    }

    pub(super) fn expired(&self) -> bool {
        !self.committed.load(Ordering::Acquire) && Instant::now() >= self.expires
    }

    async fn outcome(&self) -> bool {
        tokio::select! {
            biased;
            _ = sleep_until(self.expires) => self.committed.load(Ordering::Acquire),
            _ = self.committed_notify.notified() => true,
        }
    }
}

pub(super) async fn serve(
    peer: PeerConnection,
    ctx: HubConnectionContext,
    deadline: Arc<ConnectDeadline>,
    on_heartbeat_ack: impl Fn() + Send,
) {
    let write = peer.write.clone();
    let peer_addr = peer.addr;
    let clients = ctx.clients.clone();
    let mut lease = super::retirement::Lease::new();
    let closed = lease.closed.clone();
    let notify = lease.notify.clone();
    let expired = {
        let dispatch = super::handler::run(peer, ctx, &mut lease, &deadline, on_heartbeat_ack);
        let handler = async {
            tokio::select! {
                biased;
                _ = super::retirement::wait(&closed, &notify) => {},
                _ = dispatch => {},
            }
        };
        tokio::pin!(handler);
        tokio::select! {
            biased;
            committed = deadline.outcome() => {
                if committed {
                    // The registration commit permanently retires the deadline.
                    // Await the established handler without a timeout, including
                    // Connect-Accept transmission and ordinary identity cleanup.
                    handler.await;
                    false
                } else { true }
            }
            _ = &mut handler => deadline.expired(),
        }
    }; // An expired, unregistered handler is dropped before cleanup I/O.
    if expired {
        super::outcomes::increment(&clients.outcomes.connect_timeouts);
        // Kept unless the handler had already kept why it refused the
        // request, and was still writing the NAK when the wait ran out.
        let timeout = crate::sc::failed_requests::RequestFailure::CONNECT_TIMEOUT;
        super::peer_warnings::request_failed(&clients, &mut lease, peer_addr, None, timeout);
    }
    if lease.vmac.is_some() || lease.peer_close_observed() {
        #[cfg(test)]
        deadline.close_started.store(true, Ordering::Release);
        lease.cleanup(&clients, &write).await;
    } else if expired || lease.hub_ends() {
        let grace = Instant::now() + crate::sc::CLOSE_GRACE;
        #[cfg(test)]
        deadline.close_started.store(true, Ordering::Release);
        // The hub gives up on a peer that sent no Connect-Request in time,
        // or refused the one it sent (after the NAK, if any): an orderly
        // close (#2463), unless the peer's fault ended it first.
        let close = lease.close_message();
        let _ = before(grace, async { write.lock().await.send(close).await }).await;
    }
}

pub(super) async fn before<T>(
    expires: Instant,
    operation: impl Future<Output = T>,
) -> Result<T, ()> {
    tokio::select! {
        biased;
        _ = sleep_until(expires) => Err(()),
        value = operation => {
            if Instant::now() >= expires { Err(()) } else { Ok(value) }
        }
    }
}
