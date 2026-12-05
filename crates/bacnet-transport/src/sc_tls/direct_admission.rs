//! Direct-listener admission at TCP accept: the per-source cap on pending
//! handshakes (#2914), the physical-socket cap and the listener-wide cap on
//! pending handshakes.
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::sc_tls::pending_handshakes::{PendingHandshakes, PendingRefusal, PendingSlot};

/// One physical accepted socket, counted until the connection's task ends.
pub(super) struct AcceptGuard {
    active: Arc<AtomicUsize>,
}

impl AcceptGuard {
    fn acquire(active: &Arc<AtomicUsize>, cap: usize) -> Option<Self> {
        let mut current = active.load(Ordering::Relaxed);
        loop {
            if current >= cap {
                return None;
            }
            match active.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    return Some(Self {
                        active: Arc::clone(active),
                    });
                }
                Err(observed) => current = observed,
            }
        }
    }
}

impl Drop for AcceptGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Admit one socket accepted from `peer` on the local address `local`, or
/// refuse it: when its source already holds its share of pending
/// handshakes (checked first, so a refused source holds nothing), when
/// `active` holds `sockets` physical sockets, or when the listener holds
/// its whole share of pending handshakes. The first two refusals warn
/// through the listener's connection throttle; the last stays silent, as it
/// always was.
pub(super) fn admit(
    pending: &Arc<PendingHandshakes>,
    (active, sockets): (&Arc<AtomicUsize>, usize),
    (peer, local): (SocketAddr, Option<IpAddr>),
    warnings: &super::DirectWarnings,
) -> Option<(PendingSlot, AcceptGuard)> {
    match pending.admit((peer, local), || AcceptGuard::acquire(active, sockets)) {
        Ok(admitted) => Some(admitted),
        Err(PendingRefusal::Source) => {
            crate::warn_throttled!(
                warnings.connection,
                "direct accept refusing {peer}: its source holds {} pending handshakes",
                pending.per_source()
            );
            None
        }
        Err(PendingRefusal::Total) => {
            crate::warn_throttled!(warnings.connection, "direct accept at cap, refusing {peer}");
            None
        }
        Err(PendingRefusal::Pending) => None,
    }
}

#[cfg(test)]
#[path = "direct_source_cap_tests.rs"]
mod tests;
