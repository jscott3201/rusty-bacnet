//! What a direct listener keeps about each accepted peer's TLS session
//! (#2887), as the hub does for its clients: the decoded report, a summary
//! of bounded size with no certificate bytes in it.
//!
//! The report lives in the peer's entry in the listener's membership table,
//! so it goes when the entry does, on every path that ends the peer: a
//! close, a replacement by the same device, the listener's stop.

use std::net::SocketAddr;
use std::sync::Arc;

use super::DirectListener;
use crate::sc::ScTlsSession;
use crate::sc_frame::Vmac;

/// One accepted direct peer's TLS session, from [`DirectListener::sessions`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectListenerSession {
    /// The peer's VMAC, as its Connect-Request gave it.
    pub vmac: Vmac,
    /// The peer's device UUID, as its Connect-Request gave it.
    pub device_uuid: [u8; 16],
    /// The remote TCP endpoint.
    pub peer_address: SocketAddr,
    /// What the handshake negotiated. Only its leaf describes
    /// authentication; see [`ScTlsSession`].
    pub tls: Arc<ScTlsSession>,
}

impl DirectListener {
    /// The TLS session of each peer this listener accepted and has
    /// established, ordered by VMAC: at most one per peer, so at most the
    /// listener's accepted-peer limit
    /// ([`DirectAcceptConfig::with_max_established_peers`](super::DirectAcceptConfig::with_max_established_peers)).
    /// Each entry is a snapshot that keeps no connection alive. Peers this
    /// node dialled are not listed, even when they share the listener's
    /// table. Empty once the listener has stopped.
    pub fn sessions(&self) -> Vec<DirectListenerSession> {
        self.membership
            .accepted_sessions()
            .into_iter()
            .map(|(vmac, device_uuid, session)| DirectListenerSession {
                vmac,
                device_uuid,
                peer_address: session.peer_address,
                tls: session.tls,
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "direct_sessions_tests.rs"]
mod tests;
