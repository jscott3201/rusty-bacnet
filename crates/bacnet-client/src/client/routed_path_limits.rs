use bacnet_types::sync::MutexExt;
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex, MutexGuard as StdMutexGuard};
use std::time::{Duration, Instant as StdInstant};

use tokio::time::Instant as TokioInstant;

use crate::poll_gate::{PollGate, PollGateGuard};

use super::*;
use frames::{EarlierFrames, GenerationEnd, InDoubt};
use other_frames::OtherFrames;
pub(super) use other_frames::Sending;

/// The smallest NPDU, in octets, a router must be able to forward between
/// any two data links, the lowest of the per-link figures in Table 6-1
/// (Clause 6.6). It is the limit of a routed path nothing was set or learned
/// for ([`RoutedPathLimitSource::Default`]),
/// and also the floor of what a path can learn: a conforming router never
/// refuses a frame this small as too long, so the client does not believe a
/// reason-4 reject for a request whose largest frame is no larger.
pub const DEFAULT_ROUTED_PATH_MAX_NPDU: u16 = 228;
/// Hard bound covering gates, configured evidence, and learned evidence.
pub(super) const MAX_ROUTED_PATH_ENTRIES: usize = 256;

/// Whether a router MAC or forwarded source MAC fits a routed path: 1 to
/// [`MAX_MAC_LEN`](bacnet_npdu::MAX_MAC_LEN) octets. The NPDU codec carries no longer SADR
/// or DADR (#1141), and the network layer drops a frame from a longer
/// link-layer source (#1198), so a longer MAC could never complete a routed
/// request (#1267).
fn routed_mac_fits(length: usize) -> bool {
    (1..=bacnet_npdu::MAX_MAC_LEN).contains(&length)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct RoutedPathKey {
    immediate_router_mac: MacAddr,
    dnet: u16,
}

impl RoutedPathKey {
    fn new(immediate_router_mac: &[u8], dnet: u16) -> Self {
        Self {
            immediate_router_mac: MacAddr::from_slice(immediate_router_mac),
            dnet,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum ConfiguredLimitProvenance {
    ExplicitApi,
}

struct ConfiguredPathLimit {
    max_npdu: u16,
    provenance: ConfiguredLimitProvenance,
    observed_at: StdInstant,
}

struct LearnedPathLimit {
    exclusive_max_npdu: u16,
    observed_at: StdInstant,
}

struct ActiveRoutedSend {
    path: RoutedPathKey,
    tsm_mac: MacAddr,
    invoke_id: u8,
    owner: TransactionOwner,
    forwarded_npci_len: u16,
    ingress_floor: u64,
}

struct RoutedPathEntry {
    /// One request at a time on the path, taken only by a request as it is
    /// polled ([`PollGate`], #2759).
    gate: Arc<PollGate>,
    configured: Option<ConfiguredPathLimit>,
    learned: Option<LearnedPathLimit>,
    active: Option<ActiveRoutedSend>,
    /// The TSM key of the request that holds the path's gate, from the
    /// moment it is sized ([`RoutedPathLease::open`]) until it is installed
    /// ([`RoutedPathLimits::install_active`]): the TSM holds a request
    /// before it is installed, and in that time this is what ties the
    /// request to the path for [`RoutedPathLimits::answer_through`]
    /// (#2831). The same copy of the key then moves into the active record.
    opening: Option<MacAddr>,
    last_used: u64,
    /// The frames of requests that ended on the path and may still draw a
    /// refusal ([`frames`]).
    earlier: Option<EarlierFrames>,
    generation_attempts: u32,
    /// The largest forwarded NPDU the generation has sent, 0 before its
    /// first. A reason 4 may be for any of its frames, so a bound is learned
    /// from this one, never from a smaller frame sent after it.
    generation_largest_npdu: u16,
    generation_end: GenerationEnd,
    /// Whether a below-minimum drop on this path has been logged since its
    /// limit was last configured or cleared.
    below_minimum_warned: bool,
    /// A table-wide sequence number, unique to this entry's latest limit
    /// change: its creation, a configure or a clear. A reason 4 for a frame
    /// sized before a change teaches nothing after it
    /// ([`RoutedPathLimits::commit_learned_limit`]).
    changed: u64,
    /// [`changed`](Self::changed) as it stood when the path's latest
    /// request read its limit ([`RoutedPathLease::open`]). A change
    /// applies at once, even while a request sized before it is in flight
    /// (#2683), so a reason 4 is judged by the limit its request was sized
    /// to, not the one in force when it lands.
    sized_under: u64,
    /// A busy reject (reason 2) tied to a request on the path, which names
    /// the router if that request times out (#2724). Written on the receive
    /// side only; a later request's owner never matches it.
    busy: Option<Box<rejects::BusyNote>>,
}

impl RoutedPathEntry {
    fn new(last_used: u64) -> Self {
        Self {
            gate: Arc::new(PollGate::default()),
            configured: None,
            learned: None,
            active: None,
            opening: None,
            last_used,
            earlier: None,
            generation_attempts: 0,
            generation_largest_npdu: 0,
            generation_end: GenerationEnd::Open,
            below_minimum_warned: false,
            changed: last_used,
            sized_under: last_used,
            busy: None,
        }
    }

    /// Start a new generation: nothing sent, nothing ended.
    fn reset_generation(&mut self) {
        self.generation_attempts = 0;
        self.generation_largest_npdu = 0;
        self.generation_end = GenerationEnd::Open;
    }

    /// What the frames of ended requests put in doubt now. The clock is
    /// read only for a path that has some on record.
    fn in_doubt(&self) -> Option<InDoubt> {
        let earlier = self.earlier.as_ref()?;
        earlier.in_doubt(frames::now())
    }

    /// Remember the frames of the generation, which has ended with one that
    /// may still draw a refusal: the rows of [`frames`]'s list. Out of line,
    /// so that the drop of a lease whose request was answered on its first
    /// frame is only the check that leads here.
    #[inline(never)]
    fn remember_frames(&mut self, apdu_timeout: Duration, window: Duration) {
        let sizeless_for = match self.generation_end {
            GenerationEnd::Answered => window,
            GenerationEnd::Open => apdu_timeout,
            GenerationEnd::TimedOut | GenerationEnd::Refused | GenerationEnd::RefusedInDoubt => {
                Duration::ZERO
            }
        };
        self.earlier = Some(EarlierFrames::after(
            self.earlier,
            self.generation_largest_npdu,
            frames::now(),
            window,
            sizeless_for,
        ));
    }

    /// The largest NPDU the path carries now: its configured limit, or the
    /// conservative default, under any bound learned from a router's
    /// reason-4 reject. Inlined into [`RoutedPathLease::open`], whose code
    /// it was (#2852).
    #[inline(always)]
    fn max_npdu(&self) -> u16 {
        let configured_or_conservative =
            self.configured
                .as_ref()
                .map_or(DEFAULT_ROUTED_PATH_MAX_NPDU, |configured| {
                    tracing::trace!(
                        max_npdu = configured.max_npdu,
                        provenance = ?configured.provenance,
                        age = ?configured.observed_at.elapsed(),
                        "Using configured routed-path NPDU limit"
                    );
                    configured.max_npdu
                });
        self.learned
            .as_ref()
            .map_or(configured_or_conservative, |learned| {
                tracing::trace!(
                    exclusive_max_npdu = learned.exclusive_max_npdu,
                    age = ?learned.observed_at.elapsed(),
                    "Applying learned routed-path upper bound"
                );
                configured_or_conservative.min(learned.exclusive_max_npdu.saturating_sub(1))
            })
    }
}

struct RoutedPathState {
    entries: HashMap<RoutedPathKey, RoutedPathEntry>,
    next_use: u64,
    capacity: usize,
    /// Reason-4 rejects dropped because they could belong to an earlier
    /// request's larger frame.
    dropped_rejects: u64,
    /// Reason-4 rejects dropped because the active request's largest frame
    /// is within the conservative limit.
    below_minimum_drops: u64,
    /// Answers dropped for coming by another path than their request took
    /// ([`RoutedPathLimits::answer_through`],
    /// [`RoutedPathLimits::count_off_path_answer`]).
    off_path_answers: u64,
}

pub(super) struct RoutedPathLimits {
    state: StdMutex<RoutedPathState>,
    /// How long one attempt of a request waits for its answer.
    apdu_timeout: Duration,
    /// How long a request with no answer runs, the APDU timeout times its
    /// attempts, and how long after a request's end its frames are taken to
    /// draw a refusal ([`frames`]). The timeout is at least a millisecond
    /// (the build refuses less), so it is never nothing.
    window: Duration,
    /// The client's other frames to networks behind routers, which a
    /// refusal may be for too (#3244).
    others: OtherFrames,
    /// The client is on a node beside a server, whose replies and
    /// notifications go over the same link unseen by the client. A refusal
    /// may always be for one of them (#3244).
    beside_server: bool,
}

impl RoutedPathLimits {
    pub(super) fn new(requests: &RequestSettings, beside_server: bool) -> Self {
        Self {
            beside_server,
            ..Self::with_capacity(
                MAX_ROUTED_PATH_ENTRIES,
                requests.apdu_timeout(),
                u32::from(requests.apdu_retries()) + 1,
            )
        }
    }

    pub(super) fn with_capacity(capacity: usize, apdu_timeout: Duration, attempts: u32) -> Self {
        assert!(capacity > 0, "routed path capacity must be nonzero");
        let window = apdu_timeout.saturating_mul(attempts);
        Self {
            state: StdMutex::new(RoutedPathState {
                entries: HashMap::new(),
                next_use: 0,
                capacity,
                dropped_rejects: 0,
                below_minimum_drops: 0,
                off_path_answers: 0,
            }),
            apdu_timeout,
            window,
            others: OtherFrames::new(capacity, window),
            beside_server: false,
        }
    }

    /// Note a frame to `dnet` that is not a confirmed request's on a path,
    /// from now until the window after the returned guard drops, as its
    /// send ends: a refusal in that time may be for it. `router` is the one
    /// it goes through, or `None` for a frame broadcast on this link.
    /// [`other_frames`] lists the frames noted.
    pub(super) fn sending_other(&self, router: Option<&[u8]>, dnet: u16) -> Sending<'_> {
        self.others.sending(router, dnet)
    }

    fn state(&self) -> StdMutexGuard<'_, RoutedPathState> {
        self.state.locked()
    }

    /// See [`BACnetClient::too_long_reject_drops`].
    pub(super) fn dropped_rejects(&self) -> u64 {
        self.state().dropped_rejects
    }

    /// See [`BACnetClient::below_minimum_reject_drops`].
    pub(super) fn below_minimum_drops(&self) -> u64 {
        self.state().below_minimum_drops
    }

    /// See [`BACnetClient::off_path_answer_drops`].
    pub(super) fn off_path_answers(&self) -> u64 {
        self.state().off_path_answers
    }

    /// Counts an answer refused for the path it came by elsewhere than
    /// [`Self::answer_through`]: one relayed with this network as its SNET
    /// for a request sent straight to the station it names (#2831).
    pub(super) fn count_off_path_answer(&self) {
        let mut state = self.state();
        state.off_path_answers = state.off_path_answers.saturating_add(1);
    }

    /// Whether an answer from link station `from` to transaction
    /// (`tsm_mac`, `invoke_id`), whose SNET names `network`, may complete
    /// it (#2831). Every request through a router is the one active request
    /// on its path (router, DNET) while it is open, so the path it came
    /// through has it active. One open through another router is answered
    /// by someone else: the answer is counted and refused. Any other answer
    /// goes on as before: one for a request sent by local broadcast, which
    /// any router may relay and which takes no path, and one for no open
    /// request, which the TSM drops.
    pub(super) fn answer_through(
        &self,
        from: &[u8],
        network: u16,
        tsm_mac: &MacAddr,
        invoke_id: u8,
    ) -> bool {
        // Before its install the open request's invoke ID isn't on the
        // path yet, only its key: any answer to that key is its.
        let answers = |entry: &RoutedPathEntry| {
            entry.opening.as_ref() == Some(tsm_mac)
                || entry.active.as_ref().is_some_and(|active| {
                    active.invoke_id == invoke_id && active.tsm_mac == *tsm_mac
                })
        };
        let mut state = self.state();
        if state
            .entries
            .get(&RoutedPathKey::new(from, network))
            .is_some_and(answers)
        {
            return true;
        }
        let open_elsewhere = state.entries.values().any(answers);
        if open_elsewhere {
            state.off_path_answers = state.off_path_answers.saturating_add(1);
        }
        !open_elsewhere
    }

    /// What [`BACnetClient::routed_path_limits`] lists: each path with a
    /// configured or learned limit or a below-minimum reject seen, by router
    /// MAC and then network. One lock, as every other reader takes it.
    pub(super) fn listing(&self) -> Vec<super::RoutedPathLimit> {
        let state = self.state();
        let mut paths: Vec<super::RoutedPathLimit> = state
            .entries
            .iter()
            .filter(|(_, entry)| {
                entry.configured.is_some() || entry.learned.is_some() || entry.below_minimum_warned
            })
            .map(|(key, entry)| super::RoutedPathLimit {
                router_mac: key.immediate_router_mac.clone(),
                dnet: key.dnet,
                configured_max_npdu: entry.configured.as_ref().map(|limit| limit.max_npdu),
                learned_max_npdu: entry
                    .learned
                    .as_ref()
                    .map(|limit| limit.exclusive_max_npdu.saturating_sub(1)),
                below_minimum_reject_seen: entry.below_minimum_warned,
            })
            .collect();
        drop(state);
        paths.sort_by(|a, b| (&a.router_mac, a.dnet).cmp(&(&b.router_mac, b.dnet)));
        paths
    }

    /// Whether the path's below-minimum warning has fired and not been reset.
    #[cfg(test)]
    pub(super) fn below_minimum_warned(&self, router_mac: &[u8], dnet: u16) -> bool {
        self.state()
            .entries
            .get(&RoutedPathKey::new(router_mac, dnet))
            .is_some_and(|entry| entry.below_minimum_warned)
    }

    /// Whether the path keeps a busy reject for its active request.
    #[cfg(test)]
    pub(super) fn busy_noted(&self, router_mac: &[u8], dnet: u16) -> bool {
        self.state()
            .entries
            .get(&RoutedPathKey::new(router_mac, dnet))
            .is_some_and(|entry| entry.busy.is_some())
    }

    /// How many path entries exist, in use or idle.
    #[cfg(test)]
    pub(super) fn entry_count(&self) -> usize {
        self.state().entries.len()
    }

    /// The APDU allowance a request through `router_mac` to `dnet` would
    /// open with now ([`RoutedPathLease::open`]), after the forwarded NPCI
    /// that [`forwarded_npci_len`] measured: the path's limit, or the
    /// conservative default for a path with no entry yet. It reserves,
    /// waits for and records nothing (#2852).
    pub(super) fn allowance(&self, router_mac: &[u8], dnet: u16, forwarded_npci_len: u16) -> u16 {
        let key = RoutedPathKey::new(router_mac, dnet);
        let max_npdu = (self.state().entries.get(&key))
            .map_or(DEFAULT_ROUTED_PATH_MAX_NPDU, |entry| entry.max_npdu());
        max_npdu.saturating_sub(forwarded_npci_len)
    }

    /// Reserve the path through `router_mac` to `dnet` and take its gate. A
    /// router MAC outside [`routed_mac_fits`] is refused before any entry is
    /// reserved. The gate goes to a request only as it is polled (#2759), so
    /// one left unpolled while it waits its turn holds the path for nobody;
    /// the order is [`PollGate`]'s. A request that has the gate holds it
    /// until its lease drops, polled or not. The wait's handle on the gate
    /// keeps the entry resident. The turn is all a request waits for: an
    /// earlier one that got no answer holds up nothing once it has ended
    /// (#3240).
    pub(super) async fn acquire(
        self: &Arc<Self>,
        router_mac: &[u8],
        dnet: u16,
    ) -> Result<RoutedPathLease, Error> {
        check_router_mac(router_mac)?;
        let key = RoutedPathKey::new(router_mac, dnet);
        let gate = self.reserve_gate(&key)?;
        let gate = gate.lock_owned().await;
        Ok(RoutedPathLease {
            limits: Arc::clone(self),
            key,
            _gate: gate,
        })
    }

    fn reserve_gate(&self, key: &RoutedPathKey) -> Result<Arc<PollGate>, Error> {
        let mut state = self.state();
        let last_used = bump_use(&mut state);
        if let Some(entry) = state.entries.get_mut(key) {
            entry.last_used = last_used;
            return Ok(Arc::clone(&entry.gate));
        }

        self.make_room(&mut state)?;
        let entry = RoutedPathEntry::new(last_used);
        let gate = Arc::clone(&entry.gate);
        state.entries.insert(key.clone(), entry);
        Ok(gate)
    }

    /// Room for one more entry: on a full table, reclaim the least recently
    /// used entry that [`is_safely_reclaimable`](Self::is_safely_reclaimable),
    /// or refuse with [`Error::RoutedPathCapacityExceeded`].
    fn make_room(&self, state: &mut RoutedPathState) -> Result<(), Error> {
        if state.entries.len() >= state.capacity {
            let now = frames::now();
            let reclaim = state
                .entries
                .iter()
                .filter(|(_, entry)| Self::is_safely_reclaimable(entry, now))
                .min_by(|(key_a, entry_a), (key_b, entry_b)| {
                    entry_a
                        .last_used
                        .cmp(&entry_b.last_used)
                        .then_with(|| key_a.cmp(key_b))
                })
                .map(|(key, _)| key.clone());
            if let Some(reclaim) = reclaim {
                state.entries.remove(&reclaim);
            }
        }
        if state.entries.len() >= state.capacity {
            return Err(Error::RoutedPathCapacityExceeded {
                capacity: state.capacity,
            });
        }
        Ok(())
    }

    /// Set the path's limit to `max_npdu`, reserving its entry if the table
    /// holds none, and drop what it learned. One lock, no wait: no request
    /// sizes itself while it is held, and a request sized before keeps its
    /// size ([`RoutedPathEntry::sized_under`]). What the path remembers of
    /// ended requests stays as it is: a change of the limit takes none of
    /// their frames back. See
    /// [`BACnetClient::configure_routed_path_max_npdu`].
    pub(super) fn configure(
        &self,
        router_mac: &[u8],
        dnet: u16,
        max_npdu: u16,
    ) -> Result<(), Error> {
        check_router_mac(router_mac)?;
        let key = RoutedPathKey::new(router_mac, dnet);
        let mut guard = self.state();
        let state = &mut *guard;
        if !state.entries.contains_key(&key) {
            self.make_room(state)?;
            let created = bump_use(state);
            state
                .entries
                .insert(key.clone(), RoutedPathEntry::new(created));
        }
        let changed = bump_use(state);
        let entry = state
            .entries
            .get_mut(&key)
            .expect("the entry was found or made under this lock");
        entry.last_used = changed;
        entry.configured = Some(ConfiguredPathLimit {
            max_npdu,
            provenance: ConfiguredLimitProvenance::ExplicitApi,
            observed_at: StdInstant::now(),
        });
        entry.learned = None;
        entry.below_minimum_warned = false;
        entry.changed = changed;
        Ok(())
    }

    /// Put the path back on the default: drop its configured and learned
    /// limits. A path the table holds no entry for is left alone, with none
    /// reserved, so a clear never fails for capacity. The check and the
    /// clear take one lock (#2667). The frames of ended requests stay
    /// remembered, as for a configure. See
    /// [`BACnetClient::clear_routed_path_limit`].
    pub(super) fn clear(&self, router_mac: &[u8], dnet: u16) -> Result<(), Error> {
        check_router_mac(router_mac)?;
        let key = RoutedPathKey::new(router_mac, dnet);
        let mut guard = self.state();
        let state = &mut *guard;
        let changed = bump_use(state);
        if let Some(entry) = state.entries.get_mut(&key) {
            entry.configured = None;
            entry.learned = None;
            entry.below_minimum_warned = false;
            entry.changed = changed;
        }
        Ok(())
    }

    /// Whether `entry` holds nothing a later request depends on at `now`,
    /// read once for the whole scan of a full table. The frames of an ended
    /// request count: a path that forgot them early would take a refusal
    /// for them as the next request's own.
    fn is_safely_reclaimable(entry: &RoutedPathEntry, now: TokioInstant) -> bool {
        entry.configured.is_none()
            && entry.learned.is_none()
            && entry.active.is_none()
            && Arc::strong_count(&entry.gate) == 1
            && (entry.earlier.as_ref()).is_none_or(|earlier| earlier.in_doubt(now).is_none())
    }

    /// Make the request the TSM registered under `tsm_mac` and `invoke_id`
    /// the path's active one, taking the key its
    /// [`open`](RoutedPathLease::open) left on the path.
    pub(super) fn install_active(
        &self,
        target: ConfirmedTarget<'_>,
        tsm_mac: &[u8],
        invoke_id: u8,
        owner: TransactionOwner,
        forwarded_npci_len: u16,
        ingress_floor: u64,
    ) {
        let Some((router_mac, dest_network)) = target.routed_path() else {
            return;
        };
        let key = RoutedPathKey::new(router_mac, dest_network);
        let mut state = self.state();
        let entry = state
            .entries
            .get_mut(&key)
            .expect("the routed path lease keeps its entry resident");
        debug_assert!(
            entry.active.is_none(),
            "the per-path gate permits only one active routed request"
        );
        // A request is opened on its path before it is installed; a caller
        // that skipped the open gets its own copy of the key.
        let tsm_mac = entry
            .opening
            .take()
            .unwrap_or_else(|| MacAddr::from_slice(tsm_mac));
        entry.active = Some(ActiveRoutedSend {
            path: key,
            tsm_mac,
            invoke_id,
            owner,
            forwarded_npci_len,
            ingress_floor,
        });
    }

    pub(super) fn authorize_attempt(
        &self,
        target: ConfirmedTarget<'_>,
        tsm_mac: &MacAddr,
        invoke_id: u8,
        owner: &TransactionOwner,
        outgoing_apdu_len: usize,
    ) -> bool {
        let Some((router_mac, dest_network)) = target.routed_path() else {
            return true;
        };
        let Ok(outgoing_apdu_len) = u16::try_from(outgoing_apdu_len) else {
            return false;
        };
        let key = RoutedPathKey::new(router_mac, dest_network);
        let mut state = self.state();
        let Some(entry) = state.entries.get_mut(&key) else {
            return false;
        };
        let Some(active) = entry.active.as_ref() else {
            return false;
        };
        if active.tsm_mac != *tsm_mac
            || active.invoke_id != invoke_id
            || !active.owner.same_as(owner)
        {
            return false;
        }
        let npdu = active.forwarded_npci_len.saturating_add(outgoing_apdu_len);
        entry.generation_largest_npdu = entry.generation_largest_npdu.max(npdu);
        entry.generation_attempts = entry.generation_attempts.saturating_add(1);
        true
    }

    /// Learn from a reason 4 for a request sized while the path's limit was
    /// last changed at `changed`. A path whose limit changed since, or whose
    /// entry is gone, learns nothing: the change reset learned evidence, and
    /// the reject was for a frame sized before it.
    fn commit_learned_limit(&self, active: ActiveRoutedSend, attempted_npdu: u16, changed: u64) {
        let mut state = self.state();
        let Some(entry) = state
            .entries
            .get_mut(&active.path)
            .filter(|entry| entry.changed == changed)
        else {
            drop(state);
            tracing::debug!(
                router_mac = ?active.path.immediate_router_mac,
                dnet = active.path.dnet,
                npdu_octets = attempted_npdu,
                "Learned no routed-path limit from a reason-4 (too long) network reject: \
                 the path's limit was set or cleared after the request was sized, or the \
                 path left the table"
            );
            return;
        };
        // A learned limit stays at the conservative one or above, whatever
        // the caller passes (`claim_active` already drops smaller frames).
        let attempted_npdu = attempted_npdu.max(DEFAULT_ROUTED_PATH_MAX_NPDU + 1);
        let exclusive_max_npdu = entry.learned.as_ref().map_or(attempted_npdu, |learned| {
            learned.exclusive_max_npdu.min(attempted_npdu)
        });
        entry.learned = Some(LearnedPathLimit {
            exclusive_max_npdu,
            observed_at: StdInstant::now(),
        });
    }
}

pub(super) struct RoutedPathLease {
    limits: Arc<RoutedPathLimits>,
    key: RoutedPathKey,
    _gate: PollGateGuard<Arc<PollGate>>,
}

impl RoutedPathLease {
    /// Open the path for the request whose TSM key is `tsm_mac`, before the
    /// TSM holds it ([`RoutedPathEntry::opening`]), and return the APDU
    /// allowance left on this path after the forwarded NPCI that
    /// [`forwarded_npci_len`] measured. It also records the limit's version
    /// the request is sized under ([`RoutedPathEntry::sized_under`]).
    pub(super) fn open(&self, tsm_mac: &[u8], forwarded_npci_len: u16) -> u16 {
        let mut state = self.limits.state();
        // The path is in use from its request's turn, not from when it
        // began to wait for it.
        let last_used = bump_use(&mut state);
        let entry = state
            .entries
            .get_mut(&self.key)
            .expect("path entry remains present while its gate is held");
        entry.last_used = last_used;
        entry.sized_under = entry.changed;
        // `from_slice` copies at once; this is the request's one copy of the
        // key on the path, which its install takes.
        entry.opening = Some(MacAddr::from_slice(tsm_mac));
        entry.max_npdu().saturating_sub(forwarded_npci_len)
    }

    /// Mark the current generation answered by the device: an
    /// acknowledgment, or its Error, Reject or Abort, never a router's
    /// refusal ([`answered_by_peer`]).
    pub(super) fn mark_answered(&self) {
        let mut state = self.limits.state();
        let entry = state
            .entries
            .get_mut(&self.key)
            .expect("path entry remains present while its gate is held");
        entry.generation_end = GenerationEnd::Answered;
        entry.busy = None;
    }
}

/// The path is free for the next request the moment this one's lease drops,
/// however the request ended. When a frame of it may still draw a refusal,
/// the path remembers it first ([`frames`] lists the cases): the next
/// request's lease then finds the record in place.
impl Drop for RoutedPathLease {
    fn drop(&mut self) {
        let mut state = self.limits.state();
        let mut ended = (None, None);
        if let Some(entry) = state.entries.get_mut(&self.key) {
            entry.opening = None;
            // A busy note is the active request's alone, so it goes with
            // it. Left here it would keep that transaction's owner for as
            // long as the client lives, and a lease held past a stop waits
            // for the owner to go (#3024). Both are taken out here and
            // dropped below.
            ended = (entry.active.take(), entry.busy.take());
            match (entry.generation_end, entry.generation_attempts) {
                (_, 0) | (GenerationEnd::Answered, 1) | (GenerationEnd::Refused, _) => {}
                _ => entry.remember_frames(self.limits.apdu_timeout, self.limits.window),
            }
            entry.reset_generation();
        }
        drop(state);
        // With the lock let go of: either's owner may be the transaction's
        // last, and the last owner's drop starts a held lease's timer.
        drop(ended);
    }
}

fn bump_use(state: &mut RoutedPathState) -> u64 {
    state.next_use = state.next_use.saturating_add(1);
    state.next_use
}

/// The NPCI a router adds when it forwards a request to the DADR: the fixed
/// fields plus DADR and the SADR it fills with the local source MAC. A DADR or
/// source MAC outside [`routed_mac_fits`] is refused (#1267): an empty DADR
/// would have the remote router broadcast the request (#1278).
pub(super) fn forwarded_npci_len(
    dadr_len: usize,
    local_source_mac_len: usize,
) -> Result<u16, Error> {
    check_routed_dadr(dadr_len)?;
    if !routed_mac_fits(local_source_mac_len) {
        // The client's own MAC, a value its link keeps.
        return Err(Error::InvalidConfig(
            Refusal::new(
                "local source MAC address for routed forwarding must contain 1..={} octets",
            )
            .with_value(bacnet_npdu::MAX_MAC_LEN as u64),
        ));
    }
    Ok(u16::try_from(9 + dadr_len + local_source_mac_len)
        .expect("two addresses within bacnet_npdu::MAX_MAC_LEN fit a u16"))
}

impl<T: TransportPort + 'static> BACnetClient<T> {
    /// Configure the maximum NPDU for one immediate-router/DNET path.
    ///
    /// The change applies at once and sends nothing: it doesn't wait for a
    /// request on the path (#2683). A request waiting its turn goes out
    /// sized to the new limit. One sized before the change keeps its size,
    /// and a reject for it teaches nothing about the path. The change
    /// replaces the previous configured value and deliberately clears
    /// learned reason-4 evidence for that path. It does not clear what the
    /// client remembers of requests that ended there: a reason-4 reject
    /// that may be for a larger frame of one of them still ends no smaller
    /// request ([`too_long_reject_drops`](Self::too_long_reject_drops)).
    ///
    /// A router MAC outside 1 to [`MAX_MAC_LEN`](bacnet_npdu::MAX_MAC_LEN)
    /// octets or a DNET outside 1..=65534 is refused with
    /// [`Error::InvalidArgument`], and so is a `max_npdu` that can carry no
    /// request: one under the 50-octet minimum APDU plus the smallest NPCI a
    /// router adds to a request from this client, 10 octets and the
    /// client's own MAC (66 on B/IP, 61 on MS/TP). A limit under 228 octets
    /// is otherwise taken, for a router that forwards less than every router
    /// must. A station whose longer MAC leaves a request less than the
    /// minimum still fails that request, with [`Error::RoutedPathTooLong`].
    /// A path new to a full table of 256 paths, none of them idle, is
    /// refused with [`Error::RoutedPathCapacityExceeded`].
    pub fn configure_routed_path_max_npdu(
        &self,
        router_mac: &[u8],
        dnet: u16,
        max_npdu: u16,
    ) -> Result<(), Error> {
        check_remote_dnet(dnet)?;
        let smallest = smallest_usable_max_npdu(self.local_mac.len());
        if max_npdu < smallest {
            return Err(Error::InvalidArgument(Refusal::text(format!(
                "a routed path limit of {max_npdu} NPDU octets carries no request: after the \
                 {} octets of NPCI a router adds at the least, the APDU would be under the \
                 {}-octet minimum; give at least {smallest}",
                smallest - bacnet_encoding::apdu::MINIMUM_MESSAGE_SIZE,
                bacnet_encoding::apdu::MINIMUM_MESSAGE_SIZE,
            ))));
        }
        self.routed_path_limits
            .configure(router_mac, dnet, max_npdu)
    }

    /// Restore one immediate-router/DNET path to the conservative default.
    ///
    /// It applies at once, as a configure does, and clears both configured
    /// and learned reason-4 evidence; a path the client holds nothing for
    /// is left alone, with no entry reserved for it, so a clear never fails
    /// for capacity. Later requests therefore use the 228-octet
    /// conservative routed NPDU envelope until new evidence is supplied.
    /// The router MAC and DNET are checked as in
    /// [`configure_routed_path_max_npdu`](Self::configure_routed_path_max_npdu).
    pub fn clear_routed_path_limit(&self, router_mac: &[u8], dnet: u16) -> Result<(), Error> {
        check_remote_dnet(dnet)?;
        self.routed_path_limits.clear(router_mac, dnet)
    }
}

/// The smallest path limit that leaves a request the minimum APDU
/// ([`MINIMUM_MESSAGE_SIZE`](bacnet_encoding::apdu::MINIMUM_MESSAGE_SIZE))
/// once a router adds its NPCI ([`forwarded_npci_len`]) for the shortest
/// DADR, one octet, and the client's own MAC of `local_mac_len` octets as
/// SADR. Below it every request through the path would fail.
pub(super) fn smallest_usable_max_npdu(local_mac_len: usize) -> u16 {
    let npci = 10u16.saturating_add(u16::try_from(local_mac_len).unwrap_or(u16::MAX));
    bacnet_encoding::apdu::MINIMUM_MESSAGE_SIZE.saturating_add(npci)
}

/// A router MAC that [`routed_mac_fits`], or [`Error::InvalidArgument`].
fn check_router_mac(router_mac: &[u8]) -> Result<(), Error> {
    if !routed_mac_fits(router_mac.len()) {
        return Err(Error::InvalidArgument(
            Refusal::new("immediate router MAC address must contain 1..={} octets")
                .with_value(bacnet_npdu::MAX_MAC_LEN as u64),
        ));
    }
    Ok(())
}

/// Whether `dnet` names one remote network: 1..=65534. DNET 0 names no
/// network and 65535 is the global broadcast, so neither can key a routed path
/// or address a confirmed request (Clauses 6.2.2.1 and 6.3, #1278). The path
/// APIs and every routed confirmed request share this check;
/// [`check_router_mac`] checks the router MAC, from
/// [`RoutedPathLimits::acquire`], [`RoutedPathLimits::configure`] and
/// [`RoutedPathLimits::clear`].
pub(super) fn check_remote_dnet(dnet: u16) -> Result<(), Error> {
    if dnet == 0 || dnet == u16::MAX {
        return Err(Error::invalid_argument("routed DNET must be in 1..=65534"));
    }
    Ok(())
}

/// A DADR that names one station: 1 to [`MAX_MAC_LEN`](bacnet_npdu::MAX_MAC_LEN) octets.
/// With no DADR the router on DNET broadcasts the NPDU, and a broadcast
/// network address carries only unconfirmed requests (Clause 6.3).
fn check_routed_dadr(dadr_len: usize) -> Result<(), Error> {
    if !routed_mac_fits(dadr_len) {
        return Err(Error::InvalidArgument(
            Refusal::new("routed destination MAC address must contain 1..={} octets")
                .with_value(bacnet_npdu::MAX_MAC_LEN as u64),
        ));
    }
    Ok(())
}

/// Refuse a routed confirmed destination that does not name exactly one
/// device: a DNET [`check_remote_dnet`] refuses or a DADR outside
/// [`routed_mac_fits`]. The client's own request path runs it on the target
/// as named, before a target on the local network is sent locally, and
/// measures the forwarded NPCI with [`forwarded_npci_len`] only for a target
/// still routed.
pub(crate) fn check_routed_unicast(dnet: u16, dadr_len: usize) -> Result<(), Error> {
    check_remote_dnet(dnet)?;
    check_routed_dadr(dadr_len)
}

#[path = "routed_path_frames.rs"]
pub(in crate::client) mod frames;

#[path = "routed_path_other_frames.rs"]
mod other_frames;

#[path = "routed_path_rejects.rs"]
mod rejects;

#[cfg(test)]
#[path = "routed_path_limits_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "routed_path_gate_tests.rs"]
mod gate_tests;
