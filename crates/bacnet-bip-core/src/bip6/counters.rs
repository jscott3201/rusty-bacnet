//! What the neighbour state counted since the host last took the counts.

use super::table::{Evictions, Learn};

/// The neighbour state's counts since the last
/// [`Neighbours::take_counters`](super::Neighbours::take_counters). Each
/// saturates between takes; the host adds them to totals as wide as it
/// needs. The requests the host sends for the state (Address-Resolutions,
/// Virtual-Address-Resolutions) are the host's to count.
///
/// A resolution that ends counts once: resolved, timed out or refused. A
/// check that a quiet peer is still there is not a resolution, and its
/// failure counts in `revalidations_failed`; a send that joins a check,
/// because the peer's entry went meanwhile, makes it a resolution too,
/// counted as one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Counters {
    /// Resolutions started: sends to a VMAC the table had no address for.
    pub resolutions_started: u32,
    /// Resolutions completed by learning the VMAC's address.
    pub resolutions_resolved: u32,
    /// Resolutions that nothing answered in time.
    pub resolutions_timed_out: u32,
    /// Resolutions that failed after
    /// [`refuse_resolutions`](super::Neighbours::refuse_resolutions).
    pub resolutions_refused: u32,
    /// Sends refused at once because their VMAC failed to resolve a moment
    /// ago.
    pub sends_unreachable: u32,
    /// Sends refused because a bound on resolutions, waiting sends or
    /// queued NPDUs was reached.
    pub sends_over_limit: u32,
    /// Queued NPDUs dropped because their VMAC did not resolve, or because
    /// the state was cleared first.
    pub queued_dropped: u32,
    /// Virtual-Address-Resolutions answered.
    pub virtual_resolved: u32,
    /// Virtual-Address-Resolutions nothing answered in time.
    pub virtual_timed_out: u32,
    /// Virtual-Address-Resolutions the peer refused.
    pub virtual_refused: u32,
    /// Peers removed because a check that they were still there went
    /// unanswered.
    pub revalidations_failed: u32,
    /// Claims to a peer's VMAC from another address that were refused
    /// ([`Learn::Conflict`]).
    pub binding_conflicts: u32,
    /// Checks of a contested address on file that a refused claim started.
    pub binding_challenges_started: u32,
    /// Refused claims sent to this node by unicast that started no check:
    /// [`MAX_CHALLENGES`](super::MAX_CHALLENGES) were running, or a check
    /// of that binding had started within
    /// [`CHALLENGE_HOLDOFF`](super::CHALLENGE_HOLDOFF).
    pub binding_challenges_limited: u32,
    /// Refused claims sent to this node by unicast that started no check
    /// because their source had
    /// [`MAX_CHALLENGES_PER_CLAIMANT`](super::MAX_CHALLENGES_PER_CLAIMANT)
    /// running already.
    pub binding_challenges_limited_per_claimant: u32,
    /// Bindings that moved to another address ([`Learn::Moved`], or a claim
    /// whose check of the address on file went unanswered).
    pub bindings_moved: u32,
    /// Carried addresses not taken for a new peer because they belong to
    /// another VMAC ([`Learn::Taken`]).
    pub carried_addresses_refused: u32,
    /// Peers dropped from the full table for a new one.
    pub peers_evicted: u32,
    /// Peers dropped for a new one from the same source.
    pub peers_evicted_per_source: u32,
    /// New peers the full table did not take ([`Learn::Full`]), and
    /// bindings that could not move to their claimant for the same reason.
    pub peers_refused: u32,
    /// New peers the table did not take because their own source held its
    /// whole share ([`Learn::SourceFull`]), and bindings that could not
    /// move to their claimant for the same reason.
    pub peers_refused_per_source: u32,
}

fn add(counter: &mut u32, n: u32) {
    *counter = counter.saturating_add(n);
}

/// `n` as a count, saturating.
fn count<T: TryInto<u32>>(n: T) -> u32 {
    n.try_into().unwrap_or(u32::MAX)
}

impl Counters {
    pub(super) fn started(&mut self) {
        add(&mut self.resolutions_started, 1);
    }
    pub(super) fn resolved(&mut self) {
        add(&mut self.resolutions_resolved, 1);
    }
    pub(super) fn timed_out(&mut self) {
        add(&mut self.resolutions_timed_out, 1);
    }
    pub(super) fn refused(&mut self) {
        add(&mut self.resolutions_refused, 1);
    }
    pub(super) fn unreachable(&mut self) {
        add(&mut self.sends_unreachable, 1);
    }
    pub(super) fn over_limit(&mut self) {
        add(&mut self.sends_over_limit, 1);
    }
    pub(super) fn queued_dropped(&mut self, n: usize) {
        add(&mut self.queued_dropped, count(n));
    }
    pub(super) fn virtual_resolved(&mut self) {
        add(&mut self.virtual_resolved, 1);
    }
    pub(super) fn virtual_timed_out(&mut self) {
        add(&mut self.virtual_timed_out, 1);
    }
    pub(super) fn virtual_refused(&mut self) {
        add(&mut self.virtual_refused, 1);
    }
    pub(super) fn revalidation_failed(&mut self) {
        add(&mut self.revalidations_failed, 1);
    }
    pub(super) fn binding_conflict(&mut self) {
        add(&mut self.binding_conflicts, 1);
    }
    pub(super) fn challenge_started(&mut self) {
        add(&mut self.binding_challenges_started, 1);
    }
    pub(super) fn challenge_limited(&mut self) {
        add(&mut self.binding_challenges_limited, 1);
    }
    pub(super) fn challenge_limited_per_claimant(&mut self) {
        add(&mut self.binding_challenges_limited_per_claimant, 1);
    }
    pub(super) fn binding_moved(&mut self) {
        add(&mut self.bindings_moved, 1);
    }
    pub(super) fn carried_refused(&mut self) {
        add(&mut self.carried_addresses_refused, 1);
    }
    /// Count the peers the table dropped to make room.
    pub(super) fn evicted(&mut self, evictions: Evictions) {
        add(&mut self.peers_evicted, count(evictions.full));
        add(
            &mut self.peers_evicted_per_source,
            count(evictions.per_source),
        );
    }
    /// Count a new peer refused for want of room, by the bound that
    /// refused it.
    pub(super) fn peer_refused(&mut self, refused: Learn) {
        if refused == Learn::SourceFull {
            add(&mut self.peers_refused_per_source, 1);
        } else {
            add(&mut self.peers_refused, 1);
        }
    }
}
