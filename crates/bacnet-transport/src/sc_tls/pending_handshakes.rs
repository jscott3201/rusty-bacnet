//! Pending handshakes by source address, for the BACnet/SC hub and the
//! direct-connection listener (#2914).
//!
//! The TLS phase runs before any certificate is checked and may last the
//! whole handshake budget, so without a cap per source one host with no
//! certificate could hold every handshake slot, and every client that
//! reconnects would be dropped at accept. Each listener keeps one
//! [`PendingHandshakes`]: a count per source and the listener-wide total,
//! both taken at TCP accept and given back by the [`PendingSlot`] the
//! connection's task holds, however its handshake ends.
//!
//! A source is an IPv4 address or an IPv6 /64. An IPv4-mapped IPv6 address
//! counts as its IPv4 address, so a dual-stack listener cannot be used to
//! double a host's share. IPv6 is grouped by /64 because a host is usually
//! given a whole /64 and can use any address in it; a cap per address would
//! not hold such a host back. The price: hosts that share one /64, like
//! hosts behind one IPv4 NAT, share one cap.
//!
//! Memory is bounded by the listener-wide cap: a source is in the table only
//! while it holds a pending handshake, so there are never more sources than
//! pending handshakes.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use bacnet_types::sync::MutexExt;

/// The source a connection's pending handshake counts against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Source {
    /// An IPv4 address, or the IPv4 address in an IPv4-mapped IPv6 one.
    V4(Ipv4Addr),
    /// The first 64 bits of any other IPv6 address.
    V6(u64),
}

impl Source {
    /// The source of `ip`. The port of a socket address never takes part:
    /// one host can open a connection from every port it has.
    pub(crate) fn of(ip: IpAddr) -> Self {
        match ip.to_canonical() {
            IpAddr::V4(v4) => Self::V4(v4),
            IpAddr::V6(v6) => Self::V6((v6.to_bits() >> 64) as u64),
        }
    }
}

/// Why an accepted connection was refused, in the order the checks run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingRefusal {
    /// Its source already holds its share of pending handshakes.
    Source,
    /// The listener's own connection cap, checked next, had no room.
    Total,
    /// The listener already holds its whole share of pending handshakes.
    Pending,
}

/// One listener's pending handshakes: by source, and in all.
#[derive(Debug)]
pub(crate) struct PendingHandshakes {
    per_source: usize,
    limit: usize,
    state: Mutex<State>,
    /// Test seam: the address to count a connection from a given local
    /// port under, since a loopback test has only one source address on
    /// some platforms (macOS binds 127.0.0.2 only after an alias).
    #[cfg(test)]
    aliases: Mutex<HashMap<u16, IpAddr>>,
}

#[derive(Debug, Default)]
struct State {
    total: usize,
    sources: HashMap<Source, usize>,
}

impl PendingHandshakes {
    /// An empty table allowing `per_source` pending handshakes from one
    /// source and `limit` in all.
    pub(crate) fn new(per_source: usize, limit: usize) -> Self {
        Self {
            per_source,
            limit,
            state: Mutex::default(),
            #[cfg(test)]
            aliases: Mutex::default(),
        }
    }

    /// Admit one connection accepted from `peer`.
    ///
    /// The checks run in order under one lock, and the first that fails
    /// refuses: the source's share, then `room` (the listener's own cap on
    /// connections, which hands back what it reserved), then the
    /// listener-wide share. The source's share comes first, so a refused
    /// source holds nothing; nothing is taken unless every check passes.
    pub(crate) fn admit<R>(
        self: &Arc<Self>,
        peer: SocketAddr,
        room: impl FnOnce() -> Option<R>,
    ) -> Result<(PendingSlot, R), PendingRefusal> {
        let source = self.source(peer);
        let mut state = self.state.locked();
        if state.sources.get(&source).copied().unwrap_or(0) >= self.per_source {
            return Err(PendingRefusal::Source);
        }
        let reserved = room().ok_or(PendingRefusal::Total)?;
        if state.total >= self.limit {
            return Err(PendingRefusal::Pending);
        }
        state.total += 1;
        *state.sources.entry(source).or_insert(0) += 1;
        drop(state);
        let slot = PendingSlot {
            table: Arc::clone(self),
            source,
            held: AtomicBool::new(true),
        };
        Ok((slot, reserved))
    }

    /// Pending handshakes the listener holds now.
    pub(crate) fn total(&self) -> usize {
        self.state.locked().total
    }

    /// The most pending handshakes one source may hold.
    pub(crate) fn per_source(&self) -> usize {
        self.per_source
    }

    fn source(&self, peer: SocketAddr) -> Source {
        #[cfg(test)]
        if let Some(ip) = self.aliases.locked().get(&peer.port()) {
            return Source::of(*ip);
        }
        Source::of(peer.ip())
    }

    fn release(&self, source: Source) {
        let mut state = self.state.locked();
        state.total = state.total.saturating_sub(1);
        if let Some(count) = state.sources.get_mut(&source) {
            *count -= 1;
            if *count == 0 {
                state.sources.remove(&source);
            }
        }
    }

    /// Count a connection from local port `port` as one from `ip`.
    #[cfg(test)]
    pub(crate) fn alias(&self, port: u16, ip: IpAddr) {
        self.aliases.locked().insert(port, ip);
    }

    /// Sources holding a pending handshake now.
    #[cfg(test)]
    pub(crate) fn sources(&self) -> usize {
        self.state.locked().sources.len()
    }
}

/// One pending handshake's place in its listener's table, given back once:
/// by [`Self::release`] when the connection is established, or when the
/// slot is dropped, whichever comes first. The connection's task owns it
/// from accept, before its first poll, so a cancelled task gives it back.
#[derive(Debug)]
pub(crate) struct PendingSlot {
    table: Arc<PendingHandshakes>,
    source: Source,
    held: AtomicBool,
}

impl PendingSlot {
    /// Give the slot back now: the handshake has become an established
    /// connection. Later calls, and the drop, do nothing.
    pub(crate) fn release(&self) {
        if self.held.swap(false, Ordering::AcqRel) {
            self.table.release(self.source);
        }
    }
}

impl Drop for PendingSlot {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
#[path = "pending_handshakes_tests.rs"]
mod tests;
