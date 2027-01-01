//! A router's refusal of a routed confirmed request, the reject it sends
//! back (Clause 6.4.4): which reasons end the request, and how a reject,
//! which carries no invoke ID, is tied to one request (#2724).
//!
//! A reject goes to the station that sent the refused message: the router
//! delivers it to that station's MAC, with no DNET. One that came as a
//! broadcast (a global one with DNET 65535, or a broadcast on this link) is
//! for no one station and is dropped before its reason is read: any
//! station could send one, naming any network, to every client at once.
//!
//! A path's lease lets one confirmed request run at a time through one
//! router to one network, so a reject from that router naming that network
//! can be the active request's own. It is taken as its own only when:
//!
//! - it came from the router the request was sent to: the path is keyed by
//!   the reject's link source and its network, so a reject from another
//!   station on the link, or one naming another network, finds no request;
//! - the network layer decoded it after the request was installed on the
//!   path (its ingress sequence is assigned at that decode), so a reject
//!   decoded before the request went out is never its own;
//! - the request has sent a frame;
//! - it isn't one that may be for an earlier request on the path. Such a
//!   request ended, but a frame of it may still draw a reject, which
//!   nothing tells from the next request's own: a reason 4 is then judged
//!   by size, and any other reason by how the earlier request ended, how
//!   long ago, and whether one was ignored for it already. [`frames`] lists
//!   every way a request can end, what the path remembers of it and for how
//!   long (#3240, #3252).
//!
//! What a reason does with a reject taken that way:
//!
//! | Reason | The request |
//! | --- | --- |
//! | 0 other, 1 no route, 5 (security, before 135-2020), 6 addressing, 7 and up | ends at once with [`Error::NetworkRejected`] |
//! | 2 busy | runs on: its retries go at the normal interval, which honours the router's flow control; if they run out, [`Error::RouterBusyTimeout`] names the router |
//! | 3 unknown message type | runs on: the reason answers a network message, never an APDU |
//! | 4 too long | as before ([`Error::RoutedPathTooLong`], learned limits, #2651, #2665) |
//!
//! However a request ends, the next one on its path goes out at once. A
//! request ended by a reject says whether the device can have received it
//! ([`NetworkReject::single_frame`]). It can't have when the request sent
//! one frame and the reject was that frame's. It may have:
//!
//! - after several frames (a retry or segments), since an earlier one may
//!   have crossed the path;
//! - after one, while the reject may have been for an earlier request's
//!   frame ([`frames`]);
//! - after one, while the reject may have been for another frame of this
//!   client to that network, such as the acknowledgment of a notification or
//!   an unconfirmed request ([`other_frames`], #3244);
//! - always on a node with a server, whose replies and notifications go
//!   over the same link: the client can't see them, and the reject may have
//!   been for one (#3244);
//! - once a segment of the device's answer was taken: the request reached
//!   it, and the reject was for a SegmentACK or an Abort. The transaction
//!   says so, whatever the time ([`Tsm::answer_has_begun`]).
//!
//! Nobody is to repeat a write for a reject that wasn't its own. None of
//! this decides whether a reject ends the request, which the list above
//! does.
//!
//! What stays possible: any station that can send through the router can
//! address a reject to this station (DNET this client's network, DADR its
//! MAC, which the router delivers as its own unicast), and a station on
//! this link can send one from the router's link address. Naming the
//! network of a request in flight, such a reject ends that request early;
//! a forged Abort for its invoke ID does as much. It reaches one client at
//! a time, can't end a request to another network or through another
//! router, a local request, or one not yet sent, and changes no route or
//! limit.
//!
//! A request by local broadcast ([`Station::routed_via_local_broadcast`])
//! takes no path, so no reject is tied to it: any router on the link may
//! hear it, and one router's refusal says nothing of another's.

use bacnet_network::layer::ReceivedNetworkControl;
use bacnet_npdu::{Mac, NetworkMessageType, RejectMessageReason, RejectMessageToNetwork};
use bacnet_types::data_link::DataLink;
use bacnet_types::enums::AbortReason;
use bacnet_types::error::NetworkReject;

use super::frames::Sizeless;
use super::*;
use crate::tsm::CompletionOutcome;

/// What a reject's reason does to the request it is taken for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    /// Ends the request at once.
    Fail,
    /// Reason 4, judged by size.
    TooLong,
    /// Reason 2: the request keeps its retry timer, and the reject is kept
    /// to name the router if they run out.
    Busy,
    /// Reason 3: never a request's.
    Ignore,
}

impl Action {
    fn of(reason: RejectMessageReason) -> Self {
        match reason {
            RejectMessageReason::MESSAGE_TOO_LONG => Self::TooLong,
            RejectMessageReason::ROUTER_BUSY => Self::Busy,
            RejectMessageReason::UNKNOWN_MESSAGE_TYPE => Self::Ignore,
            // 0, 1, 5, 6 and any reason the standard doesn't define: the
            // router did not pass the request on, and a retry through it
            // is not expected to fare better.
            _ => Self::Fail,
        }
    }
}

/// A busy reject tied to the request `owner` ran on its path.
pub(super) struct BusyNote {
    owner: TransactionOwner,
    reject: NetworkReject,
}

/// A network control as this client acts on it: a Reject-Message-To-Network
/// addressed to this station alone.
struct Reject<'a> {
    control: &'a ReceivedNetworkControl,
    message: RejectMessageToNetwork,
    link: Option<DataLink>,
}

impl Reject<'_> {
    /// The reject as reported, from the path's router. `one_frame`: it was
    /// for the one frame its request had sent, so the device never received
    /// the request.
    fn report(&self, router: &MacAddr, one_frame: bool) -> NetworkReject {
        // The path's key holds a MAC that fits, so this never falls back.
        let router = Mac::from_slice(router).unwrap_or_default();
        let mut reject =
            NetworkReject::new(router, self.link, self.message.network, self.message.reason);
        if let Some(source) = self.control.npdu.source.as_ref()
            && let Ok(mac) = Mac::from_slice(&source.mac_address)
        {
            reject = reject.relayed_from(source.network, mac);
        }
        if one_frame {
            reject = reject.after_one_frame();
        }
        reject
    }
}

impl RoutedPathLimits {
    /// Act on a network-layer control the client received: a router's
    /// reject (Reject-Message-To-Network) of a routed request in flight, by
    /// its reason. `link` is the client's data link, which names the router
    /// in the error.
    pub(in crate::client) async fn handle_network_control(
        &self,
        tsm: &Arc<SyncMutex<Tsm>>,
        control: ReceivedNetworkControl,
        link: Option<DataLink>,
    ) {
        if control.npdu.message_type != Some(NetworkMessageType::REJECT_MESSAGE_TO_NETWORK) {
            return;
        }
        let Ok(message) = RejectMessageToNetwork::decode(&control.npdu.payload) else {
            return;
        };
        // Addressed to this station alone, or to no one request.
        if control.npdu.destination.is_some() || control.link_layer_group {
            tracing::debug!(
                router_mac = ?control.source_mac,
                dnet = message.network,
                "Ignored a network reject that came as a broadcast"
            );
            return;
        }
        let reject = Reject {
            control: &control,
            message,
            link,
        };
        match Action::of(message.reason) {
            Action::TooLong => self.too_long(tsm, &control, message.network),
            Action::Fail => self.refused(tsm, &reject),
            Action::Busy => self.busy(&reject),
            Action::Ignore => {}
        }
    }

    /// Out of line, as [`Self::refused`] is: inlined into the client's
    /// dispatch task, the two cost every frame it takes 5 instructions
    /// (#3244).
    #[inline(never)]
    fn too_long(&self, tsm: &Arc<SyncMutex<Tsm>>, control: &ReceivedNetworkControl, dnet: u16) {
        let Some((active, attempted_npdu, changed)) =
            self.claim_active(&control.source_mac, dnet, control.ingress_sequence)
        else {
            return;
        };
        // This error claims nothing of the device. The next request's may,
        // so this one's frame is noted when the reject may have been for
        // another.
        let _ =
            (self.others).may_have_drawn_it(&active.path.immediate_router_mac, active.path.dnet);
        let outcome = tsm.lock().complete_network_refusal_for_owner(
            &active.tsm_mac,
            active.invoke_id,
            &active.owner,
            TsmResponse::Failed(Box::new(Error::RoutedPathTooLong { dnet })),
        );
        // A change of the path's limit may run at any point here (and a
        // clear may leave the entry to be reclaimed once the request drops
        // its lease); the commit then learns nothing.
        if outcome == CompletionOutcome::Delivered {
            self.commit_learned_limit(active, attempted_npdu, changed);
        }
    }

    /// End the active request on the path through the reject's source to
    /// its network with the reject, when [`Self::claim_refused`] ties it to
    /// one.
    #[inline(never)]
    fn refused(&self, tsm: &Arc<SyncMutex<Tsm>>, reject: &Reject<'_>) {
        let control = reject.control;
        let Some((active, one_frame)) = self.claim_refused(
            &control.source_mac,
            reject.message.network,
            control.ingress_sequence,
        ) else {
            return;
        };
        // #3240's record has nothing against the one frame. What else shows
        // that the device may have it: a server beside this client, an answer
        // that has begun, or another frame the refusal may have been for.
        let one_frame = one_frame
            && !self.beside_server
            && !(tsm.lock()).answer_has_begun(&active.tsm_mac, active.invoke_id, &active.owner)
            && !(self.others)
                .may_have_drawn_it(&active.path.immediate_router_mac, active.path.dnet);
        let refusal = reject.report(&active.path.immediate_router_mac, one_frame);
        tracing::debug!(%refusal, "Routed request ended by its router's reject");
        let _ = tsm.lock().complete_network_refusal_for_owner(
            &active.tsm_mac,
            active.invoke_id,
            &active.owner,
            TsmResponse::Failed(Box::new(Error::NetworkRejected(Box::new(refusal)))),
        );
    }

    /// Keep a busy reject the active request on its path can be tied to,
    /// by the rules [`Self::claim_refused`] keeps, to name the router if
    /// the request runs out of retries. The request goes on as it was, and
    /// if it then times out, whether the device received it is unknown, as
    /// after any timeout: the note never says that it did not.
    fn busy(&self, reject: &Reject<'_>) {
        let control = reject.control;
        let key = RoutedPathKey::new(&control.source_mac, reject.message.network);
        let mut state = self.state();
        let Some(entry) = claimable(&mut state, &key, control.ingress_sequence) else {
            return;
        };
        if entry.ignores_sizeless() {
            return;
        }
        let Some(active) = entry.active.as_ref() else {
            return;
        };
        let note = BusyNote {
            owner: active.owner.clone(),
            reject: reject.report(&key.immediate_router_mac, false),
        };
        entry.busy = Some(Box::new(note));
        drop(state);
        tracing::debug!(
            router_mac = ?control.source_mac,
            dnet = reject.message.network,
            "A router is busy for a routed request's network (reject reason 2); the \
             request keeps its retries"
        );
    }

    /// Take the active request a reason 4 for `router_mac` and `dnet` ends,
    /// with the largest forwarded NPDU it has sent and the
    /// [`changed`](RoutedPathEntry::changed) number it was sized under
    /// ([`RoutedPathEntry::sized_under`]). A reject the network layer
    /// decoded before the request was installed is not its own. One that
    /// could be for an earlier request's larger frame ([`frames`]) is
    /// dropped and counted, and the request runs on to its own answer,
    /// retry or timeout. So is one claimed by a request whose largest frame is
    /// within [`DEFAULT_ROUTED_PATH_MAX_NPDU`] (counted apart): no
    /// conforming router refuses such a frame, so the reject was for other
    /// traffic, and believing it would pin the path below any link's minimum.
    /// The first such drop on a path logs a warning and marks the path,
    /// unless the request was sized before the path's latest limit change:
    /// the mark and the warning are about the limit in force.
    pub(super) fn claim_active(
        &self,
        router_mac: &[u8],
        dnet: u16,
        ingress_sequence: u64,
    ) -> Option<(ActiveRoutedSend, u16, u64)> {
        let key = RoutedPathKey::new(router_mac, dnet);
        let mut guard = self.state();
        let state = &mut *guard;
        let entry = claimable(state, &key, ingress_sequence)?;
        let largest = entry.generation_largest_npdu;
        // This check stays before the ones below: they mark a one-frame
        // generation refused, which a dropped reject must not do.
        if largest <= DEFAULT_ROUTED_PATH_MAX_NPDU {
            state.below_minimum_drops = state.below_minimum_drops.saturating_add(1);
            let entry = state
                .entries
                .get_mut(&key)
                .expect("claimable found the entry under this lock");
            let first = entry.sized_under == entry.changed
                && !std::mem::replace(&mut entry.below_minimum_warned, true);
            drop(guard);
            if first {
                tracing::warn!(
                    router_mac = ?router_mac,
                    dnet,
                    npdu_octets = largest,
                    minimum_npdu_octets = DEFAULT_ROUTED_PATH_MAX_NPDU,
                    "Ignored a reason-4 (too long) network reject for a frame within \
                     the 228-octet routed minimum of Table 6-1; a router refusing a frame that \
                     small is outside the standard. If this router really limits the path \
                     below that, requests through it time out until the path's limit is set \
                     by hand (BACnetClient::configure_routed_path_max_npdu)"
                );
            }
            return None;
        }
        let entry = state
            .entries
            .get_mut(&key)
            .expect("claimable found the entry under this lock");
        let earlier = (entry.in_doubt()).map_or(0, |in_doubt| in_doubt.largest_npdu);
        if largest < earlier {
            state.dropped_rejects = state.dropped_rejects.saturating_add(1);
            return None;
        }
        // An earlier frame within the minimum draws no reason 4, so with
        // none above it the reject is this generation's own.
        entry.refuse_generation(earlier > DEFAULT_ROUTED_PATH_MAX_NPDU);
        let sized_under = entry.sized_under;
        entry
            .active
            .take()
            .map(|active| (active, largest, sized_under))
    }

    /// Take the active request a reject that ends one at once ([`Action::Fail`])
    /// from `router_mac` for `dnet` is for, under the rules [`claimable`]
    /// keeps, with whether the reject was for the one frame it has sent.
    /// While the path ignores the reasons that carry no size, or the first
    /// of them ([`InDoubt::sizeless`]), none is taken: nothing says it isn't
    /// for an earlier request's frame, and, unlike a size, a reason for one
    /// frame says nothing of another to the same network. The request then
    /// runs on to its own answer, retry or timeout, or to the next refusal
    /// where only one is ignored (#3252).
    pub(super) fn claim_refused(
        &self,
        router_mac: &[u8],
        dnet: u16,
        ingress_sequence: u64,
    ) -> Option<(ActiveRoutedSend, bool)> {
        let key = RoutedPathKey::new(router_mac, dnet);
        let mut state = self.state();
        let entry = claimable(&mut state, &key, ingress_sequence)?;
        let in_doubt = entry.in_doubt();
        let sizeless = in_doubt.map_or(Sizeless::Taken, |in_doubt| in_doubt.sizeless);
        if sizeless != Sizeless::Taken {
            if sizeless == Sizeless::OneIgnored
                && let Some(earlier) = &mut entry.earlier
            {
                earlier.use_allowance();
            }
            drop(state);
            tracing::debug!(
                router_mac = ?router_mac,
                dnet,
                "Kept a routed request going past a network reject that may be for an \
                 earlier request's frame"
            );
            return None;
        }
        let one_frame = entry.refuse_generation(in_doubt.is_some());
        entry.active.take().map(|active| (active, one_frame))
    }
}

impl RoutedPathLease {
    /// Mark the current generation timed out, its last frame out for
    /// `waited` or longer, and take the busy reject it drew from the path:
    /// `None` when it drew none. One that waited less than the APDU timeout
    /// ended sooner than a refusal is waited for, and counts as cut off
    /// ([`GenerationEnd::Open`]).
    fn time_out(&self, waited: Duration) -> Option<NetworkReject> {
        let mut state = self.limits.state();
        let entry = state.entries.get_mut(&self.key)?;
        if waited >= self.limits.apdu_timeout {
            entry.generation_end = GenerationEnd::TimedOut;
        }
        let note = entry.busy.take()?;
        let active = entry.active.as_ref()?;
        active.owner.same_as(&note.owner).then_some(note.reject)
    }
}

impl<T: TransportPort + 'static> BACnetClient<T> {
    /// What a routed request's end leaves behind, before its caller sees
    /// `response`: an answer from the device marks the path answered; a
    /// router's refusal has the dispatch task drop any reassembly of an
    /// answer that was arriving, and sends the device nothing, as for a
    /// request cut off mid-reassembly by its timeout or its caller; a
    /// timeout marks the path timed out and, after the router said it was
    /// busy, becomes [`Error::RouterBusyTimeout`], naming that router. Any
    /// other end, a failed send among them, leaves the path's mark as it is,
    /// a request cut off. `segmented`: the request went in segments, so the
    /// abort a timeout ends it with may be its segment timer's.
    pub(in crate::client) fn settle_routed(
        &self,
        lease: &RoutedPathLease,
        transaction: (&MacAddr, u8, &TransactionOwner),
        segmented: bool,
        response: &mut Result<TsmResponse, Error>,
    ) {
        let (tsm_mac, invoke_id, owner) = transaction;
        match response {
            Ok(TsmResponse::Failed(error))
                if matches!(
                    **error,
                    Error::NetworkRejected(_) | Error::RoutedPathTooLong { .. }
                ) =>
            {
                self.enqueue_transaction_cleanup(tsm_mac, invoke_id, owner, false, None);
            }
            Err(Error::Timeout(_)) => {
                // A send that ran out of time, a segment's or another's: the
                // wait for an answer ends with the abort below. The frame
                // may have gone just now, however long the send took, so the
                // request was cut off.
                if let Some(busy) = lease.time_out(Duration::ZERO) {
                    *response = Err(Error::RouterBusyTimeout(Box::new(busy)));
                }
            }
            Err(Error::Remote(RemoteError::Abort { reason }))
                if *reason == AbortReason::TSM_TIMEOUT =>
            {
                // Which timer ran out isn't told. A segmented request's is
                // taken to be the segment timer, which may be the shorter.
                let requests = &self.config.requests;
                let waited = if segmented {
                    requests.segment_timeout()
                } else {
                    requests.apdu_timeout()
                };
                if let Some(busy) = lease.time_out(waited) {
                    *response = Err(Error::RouterBusyTimeout(Box::new(busy)));
                }
            }
            answered if answered_by_peer(answered) => lease.mark_answered(),
            _ => {}
        }
    }
}

impl RoutedPathEntry {
    /// Whether a refusal that carries no size may be for an ended
    /// request's frame, so that none is taken now.
    fn ignores_sizeless(&self) -> bool {
        self.in_doubt()
            .is_some_and(|in_doubt| in_doubt.sizeless != Sizeless::Taken)
    }

    /// A router's refusal was taken for the generation. Returns whether it
    /// was for the one frame the generation sent: not after several, and not
    /// while it may have been for an ended request's frame, `in_doubt`. Then
    /// the generation's own may still draw one.
    fn refuse_generation(&mut self, in_doubt: bool) -> bool {
        if self.generation_attempts != 1 {
            return false;
        }
        self.generation_end = if in_doubt {
            GenerationEnd::RefusedInDoubt
        } else {
            GenerationEnd::Refused
        };
        !in_doubt
    }
}

/// The entry at `key` when a reject the network layer decoded at
/// `ingress_sequence` may be its active request's: a request is active on
/// the path, has sent a frame, and was installed before that decode.
fn claimable<'a>(
    state: &'a mut RoutedPathState,
    key: &RoutedPathKey,
    ingress_sequence: u64,
) -> Option<&'a mut RoutedPathEntry> {
    let entry = state.entries.get_mut(key)?;
    let active = entry.active.as_ref()?;
    (entry.generation_attempts > 0
        && active.path == *key
        && ingress_sequence > active.ingress_floor)
        .then_some(entry)
}

#[cfg(test)]
#[path = "routed_path_reject_tests.rs"]
mod tests;
