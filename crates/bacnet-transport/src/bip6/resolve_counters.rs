//! What the B/IPv6 transport's send side did to find its peers (U.5): the
//! resolutions it ran, the requests it sent for them, and the sends it
//! refused or dropped while they ran. The receive path keeps its own counts
//! ([`Bip6ReceiveCounters`](super::Bip6ReceiveCounters)), which are about
//! datagrams received.

use std::sync::atomic::{AtomicU64, Ordering};

use bacnet_bip_core::bip6::Counters;

/// The send side's resolution counts since the transport was created. The
/// totals survive stop and restart. Each field is read on its own, so a
/// snapshot taken while sends run need not add up across fields.
///
/// A resolution that ends counts once: resolved, timed out or refused. A
/// check that a quiet peer is still there (a send starts one after five
/// minutes of silence from the peer) is not a resolution: its queries count
/// in `revalidations_sent` and its failure in `revalidations_failed`. A send
/// that joins a check, because the peer's entry went meanwhile, makes it a
/// resolution too, counted as one.
///
/// The `binding_` and `peers_` fields are about the table itself: what it
/// refused to take, what it checked, and whom it dropped (#2837, #2971). The
/// `probe_` fields are about the VMAC collision probe a start runs.
///
/// It is `#[non_exhaustive]`, so a later counter isn't a breaking change:
/// read its fields, or start from `Default` in a test.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Bip6ResolutionCounters {
    /// Resolutions started: sends to a VMAC the table had no address for.
    pub resolutions_started: u64,
    /// Resolutions completed by learning the VMAC's address.
    pub resolutions_resolved: u64,
    /// Resolutions that nothing answered in time.
    pub resolutions_timed_out: u64,
    /// Resolutions that failed after the configured BBMD refused to pass an
    /// Address-Resolution on (Address-Resolution NAK), as for a foreign
    /// device it has no registration for.
    pub resolutions_refused: u64,
    /// Address-Resolution messages sent, first attempts and retries.
    pub address_resolutions_sent: u64,
    /// Sends refused at once because their VMAC failed to resolve a moment
    /// ago.
    pub sends_unreachable: u64,
    /// Sends refused because a bound on resolutions, waiting sends or
    /// queued NPDUs was reached.
    pub sends_over_limit: u64,
    /// Queued NPDUs dropped because their VMAC did not resolve, or because
    /// the transport stopped first.
    pub queued_dropped: u64,
    /// Virtual-Address-Resolution messages sent.
    pub virtual_resolutions_sent: u64,
    /// Virtual-Address-Resolutions answered.
    pub virtual_resolved: u64,
    /// Virtual-Address-Resolutions nothing answered in time.
    pub virtual_timed_out: u64,
    /// Virtual-Address-Resolutions the peer refused.
    pub virtual_refused: u64,
    /// Virtual-Address-Resolutions sent to a quiet peer's address on file,
    /// to check it is still there.
    pub revalidations_sent: u64,
    /// Peers removed because a check that they were still there went
    /// unanswered.
    pub revalidations_failed: u64,
    /// Claims to a peer's VMAC from another address that were refused
    /// (#2837): a datagram sent to this node, when the address on file ever
    /// spoke for the VMAC; one sent to a group, when it did so within the
    /// last five minutes; or an address carried in a forwarded message, at
    /// any time. Each is either a peer that moved or a forgery.
    pub binding_conflicts: u64,
    /// Checks of a contested address on file that a refused claim started
    /// at once: Virtual-Address-Resolutions to that address, up to three a
    /// second apart.
    pub binding_challenges_started: u64,
    /// Refused claims sent to this node by unicast that started no check,
    /// because sixteen were running, or because a check of that binding had
    /// started within ten seconds: one a claim started, which may still be
    /// running, or one a send started.
    pub binding_challenges_limited: u64,
    /// Refused claims sent to this node by unicast that started no check
    /// because their source had two running already: an address on this
    /// node's link, or a /64 off it. Such a claim takes none of the sixteen
    /// places and leaves the binding's ten seconds untouched.
    pub binding_challenges_limited_per_claimant: u64,
    /// Virtual-Address-Resolutions sent for those checks.
    pub binding_challenge_queries_sent: u64,
    /// Bindings that moved to another address: a claim whose check of the
    /// address on file went unanswered; a datagram to a group from a peer
    /// whose address on file had been quiet for five minutes; or a datagram
    /// from a peer the table knew only from a forwarded message.
    pub bindings_moved: u64,
    /// Addresses carried in forwarded messages that the table did not take
    /// for a new peer because they belong to another VMAC.
    pub carried_addresses_refused: u64,
    /// Peers dropped from the full table for a new one: those never heard
    /// directly first, then the one heard directly longest ago, and never
    /// one heard directly within the last five minutes.
    pub peers_evicted: u64,
    /// Peers dropped for a new one from the same source, under the same
    /// rule: an address on this node's link may hold 16 peers, and a /64
    /// off it 1,024 (#2971).
    pub peers_evicted_per_source: u64,
    /// New peers the full table did not take: every peer that could give
    /// way had been heard directly within the last five minutes, or the
    /// newcomer's address was only a carried one and the rest were heard
    /// directly. A frame from such a peer is still handed up and answered,
    /// and each reply to it resolves its address anew, with up to three
    /// Address-Resolutions to the group. A binding that could not move to
    /// its claimant after an unanswered check, for want of room, is counted
    /// here or in `peers_refused_per_source`, by the bound that refused it.
    pub peers_refused: u64,
    /// New peers the table did not take because their own source held its
    /// whole share, 16 for an address on the link and 1,024 for a /64 off
    /// it, and none of those peers could give way. An NPDU from such a peer
    /// is dropped (`source_share_full` in the receive counters), while its
    /// address-resolution messages are still answered and taken as
    /// answers; one named
    /// in a forwarded message is not learned. It also counts a binding that
    /// could not move to a claimant for the same reason, after a check
    /// nothing answered: that VMAC is then forgotten.
    pub peers_refused_per_source: u64,
    /// Answers to the start-up probe from a node on the link that already
    /// uses this node's VMAC (#2971). With a configured Device instance the
    /// first is probed again before the start is refused.
    pub probe_collisions: u64,
    /// Answers to the start-up probe that claimed this node's VMAC from a
    /// source that is neither link-local nor inside one of the interface's
    /// prefixes: not taken as a collision (#2971). This stops a host that
    /// can't forge a source on the link; where routers don't check sources,
    /// one that can still passes.
    pub probe_off_link_ignored: u64,
}

/// The counts behind [`Bip6ResolutionCounters`].
#[derive(Debug, Default)]
pub(super) struct ResolutionCounts {
    resolutions_started: AtomicU64,
    resolutions_resolved: AtomicU64,
    resolutions_timed_out: AtomicU64,
    resolutions_refused: AtomicU64,
    address_resolutions_sent: AtomicU64,
    sends_unreachable: AtomicU64,
    sends_over_limit: AtomicU64,
    queued_dropped: AtomicU64,
    virtual_resolutions_sent: AtomicU64,
    virtual_resolved: AtomicU64,
    virtual_timed_out: AtomicU64,
    virtual_refused: AtomicU64,
    revalidations_sent: AtomicU64,
    revalidations_failed: AtomicU64,
    binding_conflicts: AtomicU64,
    binding_challenges_started: AtomicU64,
    binding_challenges_limited: AtomicU64,
    binding_challenges_limited_per_claimant: AtomicU64,
    binding_challenge_queries_sent: AtomicU64,
    bindings_moved: AtomicU64,
    carried_addresses_refused: AtomicU64,
    peers_evicted: AtomicU64,
    peers_evicted_per_source: AtomicU64,
    peers_refused: AtomicU64,
    peers_refused_per_source: AtomicU64,
    probe_collisions: AtomicU64,
    probe_off_link_ignored: AtomicU64,
}

fn add(counter: &AtomicU64, n: u64) {
    counter.fetch_add(n, Ordering::Relaxed);
}

impl ResolutionCounts {
    /// Add what the neighbour state counted since its counts were last
    /// taken. The requests sent for it and the probe's counts are added
    /// here, by the code that sends and probes.
    pub(super) fn add(&self, counted: Counters) {
        // Nearly every send and learn counts nothing.
        if counted == Counters::default() {
            return;
        }
        add(
            &self.resolutions_started,
            u64::from(counted.resolutions_started),
        );
        add(
            &self.resolutions_resolved,
            u64::from(counted.resolutions_resolved),
        );
        add(
            &self.resolutions_timed_out,
            u64::from(counted.resolutions_timed_out),
        );
        add(
            &self.resolutions_refused,
            u64::from(counted.resolutions_refused),
        );
        add(
            &self.sends_unreachable,
            u64::from(counted.sends_unreachable),
        );
        add(&self.sends_over_limit, u64::from(counted.sends_over_limit));
        add(&self.queued_dropped, u64::from(counted.queued_dropped));
        add(&self.virtual_resolved, u64::from(counted.virtual_resolved));
        add(
            &self.virtual_timed_out,
            u64::from(counted.virtual_timed_out),
        );
        add(&self.virtual_refused, u64::from(counted.virtual_refused));
        add(
            &self.revalidations_failed,
            u64::from(counted.revalidations_failed),
        );
        add(
            &self.binding_conflicts,
            u64::from(counted.binding_conflicts),
        );
        add(
            &self.binding_challenges_started,
            u64::from(counted.binding_challenges_started),
        );
        add(
            &self.binding_challenges_limited,
            u64::from(counted.binding_challenges_limited),
        );
        add(
            &self.binding_challenges_limited_per_claimant,
            u64::from(counted.binding_challenges_limited_per_claimant),
        );
        add(&self.bindings_moved, u64::from(counted.bindings_moved));
        add(
            &self.carried_addresses_refused,
            u64::from(counted.carried_addresses_refused),
        );
        add(&self.peers_evicted, u64::from(counted.peers_evicted));
        add(
            &self.peers_evicted_per_source,
            u64::from(counted.peers_evicted_per_source),
        );
        add(&self.peers_refused, u64::from(counted.peers_refused));
        add(
            &self.peers_refused_per_source,
            u64::from(counted.peers_refused_per_source),
        );
    }
    pub(super) fn address_resolution_sent(&self) {
        add(&self.address_resolutions_sent, 1);
    }
    pub(super) fn virtual_sent(&self) {
        add(&self.virtual_resolutions_sent, 1);
    }
    pub(super) fn revalidation_sent(&self) {
        add(&self.revalidations_sent, 1);
    }
    pub(super) fn challenge_query_sent(&self) {
        add(&self.binding_challenge_queries_sent, 1);
    }
    pub(super) fn probe_collision(&self) {
        add(&self.probe_collisions, 1);
    }
    pub(super) fn probe_off_link(&self) {
        add(&self.probe_off_link_ignored, 1);
    }

    /// The counts so far.
    pub(super) fn snapshot(&self) -> Bip6ResolutionCounters {
        let get = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        Bip6ResolutionCounters {
            resolutions_started: get(&self.resolutions_started),
            resolutions_resolved: get(&self.resolutions_resolved),
            resolutions_timed_out: get(&self.resolutions_timed_out),
            resolutions_refused: get(&self.resolutions_refused),
            address_resolutions_sent: get(&self.address_resolutions_sent),
            sends_unreachable: get(&self.sends_unreachable),
            sends_over_limit: get(&self.sends_over_limit),
            queued_dropped: get(&self.queued_dropped),
            virtual_resolutions_sent: get(&self.virtual_resolutions_sent),
            virtual_resolved: get(&self.virtual_resolved),
            virtual_timed_out: get(&self.virtual_timed_out),
            virtual_refused: get(&self.virtual_refused),
            revalidations_sent: get(&self.revalidations_sent),
            revalidations_failed: get(&self.revalidations_failed),
            binding_conflicts: get(&self.binding_conflicts),
            binding_challenges_started: get(&self.binding_challenges_started),
            binding_challenges_limited: get(&self.binding_challenges_limited),
            binding_challenges_limited_per_claimant: get(
                &self.binding_challenges_limited_per_claimant
            ),
            binding_challenge_queries_sent: get(&self.binding_challenge_queries_sent),
            bindings_moved: get(&self.bindings_moved),
            carried_addresses_refused: get(&self.carried_addresses_refused),
            peers_evicted: get(&self.peers_evicted),
            peers_evicted_per_source: get(&self.peers_evicted_per_source),
            peers_refused: get(&self.peers_refused),
            peers_refused_per_source: get(&self.peers_refused_per_source),
            probe_collisions: get(&self.probe_collisions),
            probe_off_link_ignored: get(&self.probe_off_link_ignored),
        }
    }
}
