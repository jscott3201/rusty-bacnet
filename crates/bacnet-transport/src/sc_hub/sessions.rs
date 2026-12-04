//! What the hub keeps about each registered client's TLS session (#2871):
//! the decoded report, and how many sessions are hybrid or classical.
//!
//! A registry entry holds one `Arc<ScTlsSession>`: a decoded summary of
//! bounded size (under 1.5 KiB) whatever the client sent, with no
//! certificate bytes in it. That bounds this report, not the hub: the TLS
//! library keeps the chain a client presented for the life of its
//! connection, and in the resumption state of its session cache, up to the
//! hub's peer chain limit (#2891) and the library's limit on a
//! certificate message. The counts cannot
//! drift from the registry: an entry carries a token that adds one when it
//! is made and takes one away when the entry is dropped, on every path
//! that removes a client.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::sc::{ScKeyExchangeKind, ScTlsSession};
use crate::sc_frame::Vmac;

/// One registered client's TLS session, from [`ScHub::sessions`](super::ScHub::sessions).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScHubSession {
    /// The client's VMAC.
    pub vmac: Vmac,
    /// The client's device UUID, as its Connect-Request gave it.
    pub device_uuid: [u8; 16],
    /// The remote TCP endpoint, which may be a proxy.
    pub peer_address: SocketAddr,
    /// What the handshake negotiated. Only its leaf describes
    /// authentication; see [`ScTlsSession`].
    pub tls: Arc<ScTlsSession>,
}

/// Registered sessions by the kind of their key exchange.
#[derive(Default)]
pub(super) struct SessionCounts {
    hybrid: AtomicUsize,
    classical: AtomicUsize,
}

impl SessionCounts {
    fn of(&self, kind: ScKeyExchangeKind) -> Option<&AtomicUsize> {
        match kind {
            ScKeyExchangeKind::Hybrid => Some(&self.hybrid),
            ScKeyExchangeKind::Classical => Some(&self.classical),
            ScKeyExchangeKind::Unknown => None,
        }
    }

    /// Registered sessions whose key exchange is hybrid.
    pub(super) fn hybrid(&self) -> usize {
        self.hybrid.load(Ordering::Relaxed)
    }

    /// Registered sessions whose key exchange is classical.
    pub(super) fn classical(&self) -> usize {
        self.classical.load(Ordering::Relaxed)
    }
}

/// A registry entry's session and its place in the counts.
pub(super) struct RegisteredSession {
    pub(super) peer_address: SocketAddr,
    pub(super) tls: Arc<ScTlsSession>,
    counts: Arc<SessionCounts>,
}

impl RegisteredSession {
    /// Count `tls` in and log its group against the client's VMAC.
    pub(super) fn new(
        vmac: Vmac,
        peer_address: SocketAddr,
        tls: Arc<ScTlsSession>,
        counts: &Arc<SessionCounts>,
    ) -> Self {
        if let Some(count) = counts.of(tls.key_exchange_kind()) {
            count.fetch_add(1, Ordering::Relaxed);
        }
        match tls.key_exchange() {
            Some(group) => tracing::debug!(
                "Hub: client {peer_address} (vmac={vmac:02x?}) registered over key exchange \
                 {group} ({})",
                group.kind().as_str()
            ),
            None => tracing::debug!(
                "Hub: client {peer_address} (vmac={vmac:02x?}) registered; the TLS library \
                 named no key-exchange group"
            ),
        }
        Self {
            peer_address,
            tls,
            counts: Arc::clone(counts),
        }
    }
}

/// Give the client just registered as `vmac` its TLS session, counted in
/// `counts`. A connection made without TLS (a test's) has none.
pub(super) fn attach(
    clients: &mut std::collections::HashMap<Vmac, super::client::HubClient>,
    vmac: Vmac,
    peer_address: SocketAddr,
    tls: &Option<Arc<ScTlsSession>>,
    counts: &Arc<SessionCounts>,
) {
    if let (Some(client), Some(tls)) = (clients.get_mut(&vmac), tls) {
        client.session = Some(RegisteredSession::new(
            vmac,
            peer_address,
            Arc::clone(tls),
            counts,
        ));
    }
}

impl Drop for RegisteredSession {
    fn drop(&mut self) {
        if let Some(count) = self.counts.of(self.tls.key_exchange_kind()) {
            count.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

impl super::ScHub {
    /// The TLS session of each registered client: at most one entry per
    /// client, so at most the hub's client limit. Each entry is a snapshot
    /// that keeps no connection alive.
    pub async fn sessions(&self) -> Vec<ScHubSession> {
        self.clients
            .lock()
            .await
            .iter()
            .filter_map(|(vmac, client)| {
                let session = client.session.as_ref()?;
                Some(ScHubSession {
                    vmac: *vmac,
                    device_uuid: client.device_uuid,
                    peer_address: session.peer_address,
                    tls: Arc::clone(&session.tls),
                })
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "sessions_tests.rs"]
mod tests;
