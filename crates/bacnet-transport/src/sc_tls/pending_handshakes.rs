//! Pending handshakes by source address, for the BACnet/SC hub and the
//! direct-connection listener (#2914).
//!
//! A connection is pending from TCP accept until it is established: through
//! TLS, the WebSocket upgrade and the Connect exchange. TLS runs before any
//! certificate is checked and each stage may last its whole budget, so
//! without a cap per source one host with no certificate could hold every
//! pending slot, and every client that reconnects would be dropped at
//! accept. Each listener keeps one [`PendingHandshakes`]: a count per source
//! and the listener-wide total, both taken at TCP accept and given back by
//! the [`PendingSlot`] the connection's task holds, however it ends.
//!
//! The cap per source can be soft: a listener may apply it only once it
//! holds a given number of pending handshakes. The hub applies it from half
//! of its handshake cap, because a refusal at accept looks to a client like
//! a dead hub and costs it a whole reconnect round, so a burst from one site
//! is refused only while the hub is under pressure. A direct listener's
//! pending total is small, so it applies its cap always.
//!
//! A source is an IPv4 address, an off-link IPv6 /64, or a whole on-link
//! IPv6 address. An IPv4-mapped IPv6 address counts as its IPv4 address, so
//! a dual-stack listener cannot be used to double a host's share. An
//! off-link IPv6 peer is grouped by /64 because a host is usually given a
//! whole /64 and can use any address in it; a cap per address would not
//! hold such a host back. The price: hosts that share one /64, like hosts
//! behind one IPv4 NAT, share one cap. On-link peers are not grouped: a
//! link-local address (`fe80::/10`), or one in the /64 of the address the
//! listener accepted on, belongs to a neighbour, and all neighbours share
//! that prefix, so grouping them would put the whole link under one cap.
//! The trade-off: a host on that link that can claim many addresses gets
//! no per-source limit there; the hub-wide cap, or a direct listener's
//! pending total, still holds. That is the same exposure an IPv4 LAN has
//! to ARP spoofing. Peers translated through NAT64 (`64:ff9b::/96`) are
//! off-link and share one source.
//!
//! Memory is bounded by the listener-wide cap: a source is in the table only
//! while it holds a pending handshake, so there are never more sources than
//! pending handshakes.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use bacnet_types::sync::MutexExt;

/// The source a connection's pending handshake counts against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Source {
    /// An IPv4 address, or the IPv4 address in an IPv4-mapped IPv6 one.
    V4(Ipv4Addr),
    /// The first 64 bits of an off-link IPv6 address.
    V6Net(u64),
    /// A whole on-link IPv6 address.
    V6Host(Ipv6Addr),
}

impl Source {
    /// The source of `peer`, accepted on the local address `local`. The
    /// port of a socket address never takes part: one host can open a
    /// connection from every port it has.
    pub(crate) fn of(peer: IpAddr, local: Option<IpAddr>) -> Self {
        match peer.to_canonical() {
            IpAddr::V4(v4) => Self::V4(v4),
            IpAddr::V6(v6) if v6.is_unicast_link_local() || on_link(v6, local) => Self::V6Host(v6),
            IpAddr::V6(v6) => Self::V6Net(net(v6)),
        }
    }
}

/// The /64 of an IPv6 address.
fn net(v6: Ipv6Addr) -> u64 {
    (v6.to_bits() >> 64) as u64
}

/// Whether `peer` is in the /64 of the IPv6 address the listener accepted
/// it on.
fn on_link(peer: Ipv6Addr, local: Option<IpAddr>) -> bool {
    match local.map(|local| local.to_canonical()) {
        Some(IpAddr::V6(local)) if !local.is_unspecified() => net(local) == net(peer),
        _ => false,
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
    /// The pending total from which the cap per source applies; zero
    /// applies it always.
    source_cap_from: usize,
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
    /// An empty table allowing `limit` pending handshakes in all, and
    /// `per_source` from one source once it holds `source_cap_from` (zero
    /// for always).
    pub(crate) fn new(per_source: usize, limit: usize, source_cap_from: usize) -> Self {
        Self {
            per_source,
            limit,
            source_cap_from,
            state: Mutex::default(),
            #[cfg(test)]
            aliases: Mutex::default(),
        }
    }

    /// Admit one connection accepted from `peer` on the local address
    /// `local`.
    ///
    /// The checks run in order under one lock, and the first that fails
    /// refuses: the source's share (only once the listener holds
    /// `source_cap_from` pending handshakes), then `room` (the listener's
    /// own cap on connections, which hands back what it reserved), then the
    /// listener-wide share. The source's share comes first, so a refused
    /// source holds nothing; nothing is taken unless every check passes.
    pub(crate) fn admit<R>(
        self: &Arc<Self>,
        (peer, local): (SocketAddr, Option<IpAddr>),
        room: impl FnOnce() -> Option<R>,
    ) -> Result<(PendingSlot, R), PendingRefusal> {
        let source = self.source(peer, local);
        let mut state = self.state.locked();
        let capped = state.total >= self.source_cap_from;
        if capped && state.sources.get(&source).copied().unwrap_or(0) >= self.per_source {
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

    fn source(&self, peer: SocketAddr, local: Option<IpAddr>) -> Source {
        #[cfg(test)]
        if let Some(ip) = self.aliases.locked().get(&peer.port()) {
            return Source::of(*ip, local);
        }
        Source::of(peer.ip(), local)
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
