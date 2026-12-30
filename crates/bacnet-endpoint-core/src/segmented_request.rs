//! The answering side's reassembly of segmented Confirmed-Requests (Clause
//! 5.4.5), without I/O (#2646).
//!
//! [`SegmentedRequests`] keeps every transfer in progress on one role, decides
//! what each received segment draws (a Segment-ACK, nothing, an Abort) and
//! hands back the whole request once its last segment is in. The caller sends
//! what it is told to, along the segment's own reply path, and executes the
//! request it gets back as if it had come in one APDU. The full server
//! reassembles every segmented request with it (#2742), and a full client
//! the notifications it executes, under the same limits, reasons and timers.
//!
//! # What a segment draws
//!
//! - Segment zero opens a transfer and is acknowledged at once with the
//!   window the requester proposed (1 to 127; any other proposal draws
//!   WINDOW_SIZE_OUT_OF_RANGE). A conforming requester sends segment zero
//!   alone and waits for that acknowledgment (Clause 5.4.4.1).
//! - Each next segment in order is saved. The one that fills the window
//!   (segment zero's number, or the last acknowledged one's, plus the window)
//!   and the last segment are acknowledged; the others draw nothing.
//! - A segment already acknowledged in this window is a duplicate: up to a
//!   window's worth are discarded, and the next draws a negative Segment-ACK
//!   for the last segment saved. Any other segment out of order draws that
//!   negative acknowledgment at once (Clause 5.4.5.2).
//! - A segment other than zero with no transfer open draws
//!   INVALID_APDU_IN_THIS_STATE, as does a segment whose transfer opened
//!   from another trust context or through another local route; the transfer
//!   then ends (RB-07, fail closed).
//! - A segment that names another service than its transfer's first segment,
//!   whatever its sequence number, draws INVALID_APDU_IN_THIS_STATE too, and
//!   the transfer ends: neither request is handed on (#3257). A requester
//!   that restarted and reuses the invoke ID for another service meets this
//!   once, and its next try opens a transfer.
//! - Every Segment-ACK and Abort here has the server bit set: the side that
//!   reassembles a request is the one answering it.
//!
//! # Limits
//!
//! Fixed, and the full server's: [`MAX_TRANSFERS`] transfers at once,
//! [`MAX_TRANSFERS_PER_PEER`] of them from one peer, [`MAX_SAVED_BYTES`] of
//! saved segments across them, [`MAX_SEGMENTS`] segments in one request
//! (the sequence number's range: one more would overwrite segment zero), or
//! fewer where the role states a smaller count
//! ([`SegmentedRequests::with_max_segments`]). A new transfer past the
//! first two draws BUFFER_OVERFLOW or OUT_OF_RESOURCES; a segment past the
//! last two ends its transfer with BUFFER_OVERFLOW.
//!
//! A caller that leaves a due transfer open for a while (it was held up
//! itself, and what came meanwhile goes first) asks
//! [`SegmentedRequests::make_room`] before it takes a segment, so that no
//! limit refuses the segment for the sake of a transfer that is over (#3277).
//! The peer that asks pays first: its own due transfers end before another
//! peer's, whose next segment may be waiting behind this one.
//!
//! # Timers
//!
//! Two clocks run on each transfer, and the first to run out ends it:
//!
//! - silence: past four segment timeouts with no segment at all, it ends
//!   without a word, as Clause 5.4.5.2 has it (the requester has given up);
//! - progress: [`PROGRESS_TIMEOUT`] with no new segment saved, whatever
//!   else came, and it ends with an Abort (OTHER), so a peer can't hold a
//!   slot by repeating itself.
//!
//! A requester that goes quiet midway starts both at once. With a segment
//! timeout under 4 s, silence ends the transfer first, without a word; from
//! 4 s up, the Device default of 5 s among them, the progress clock does,
//! and the requester gets the Abort. [`SegmentedRequests::expire`] applies
//! both; the caller runs it at [`SegmentedRequests::next_deadline`].
//!
//! The requester can't go on before it has its Segment-ACK, so the time a
//! link holds a transfer's own Segment-ACK counts against neither clock: the
//! caller hands it to [`SegmentedRequests::resume`]. A requester that only
//! repeats itself thus keeps its transfer for [`PROGRESS_TIMEOUT`] plus the
//! time its Segment-ACKs were held (#3277). The sum of those holds has no
//! limit of its own.
//!
//! A requester that gave up without an Abort may use its invoke ID again
//! while the old transfer is due but not yet ended. Its new first segment
//! ends the old one through [`SegmentedRequests::forget_due`], without the
//! Abort that it would take for its new request (#3277).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use bacnet_encoding::apdu::{ConfirmedRequest, SegmentAck};
use bacnet_encoding::npdu::NpduAddress;
use bacnet_encoding::segmentation::{SegmentReceiver, duplicate_in_window};
use bacnet_network::response_route::ResponseRoute;
use bacnet_transport::port::TransportProvenance;
use bacnet_types::MacAddr;
use bacnet_types::enums::AbortReason;
use bytes::Bytes;

/// Transfers one role reassembles at once.
pub const MAX_TRANSFERS: usize = 128;

/// Transfers from one peer (its address, or its network and address behind
/// a router) at once. A resource share, not a guarantee to an authenticated
/// peer.
pub const MAX_TRANSFERS_PER_PEER: usize = 16;

/// Saved segment bytes across one role's transfers: the service data only,
/// not the bookkeeping around it.
pub const MAX_SAVED_BYTES: usize = 4 * 1024 * 1024;

/// Segments in one request. The sequence number counts modulo 256, so the
/// 257th would land on segment zero's slot.
pub const MAX_SEGMENTS: usize = 256;

/// Service data in one segment that a [`SegmentReceiver`] saves; it refuses
/// more.
const MAX_SEGMENT_DATA: usize = 1476;

/// The window sizes a requester may propose (Clause 20.1.2.8).
const WINDOWS: std::ops::RangeInclusive<u8> = 1..=127;

/// How long a transfer may go without saving a new segment, whatever else
/// it hears, before it ends with an Abort. A local defence, not a timer of
/// the standard's.
pub const PROGRESS_TIMEOUT: Duration = Duration::from_secs(16);

/// A transfer's identity: the peer (its address, or for a routed peer its
/// network and address with the router left out), its invoke ID, and the
/// trust context its first segment came in (RB-07).
pub type TransferKey = (MacAddr, Option<NpduAddress>, u8, TransportProvenance);

/// The key a segment from `source_mac` (and `source_network`, behind a
/// router) with `invoke_id` belongs to.
pub fn transfer_key(
    source_mac: &[u8],
    source_network: Option<&NpduAddress>,
    invoke_id: u8,
    provenance: TransportProvenance,
) -> TransferKey {
    match source_network {
        // A routed peer keeps one transfer whichever router brings it.
        Some(address)
            if (1..=0xFFFE).contains(&address.network) && !address.mac_address.is_empty() =>
        {
            (MacAddr::new(), Some(address.clone()), invoke_id, provenance)
        }
        _ => (
            MacAddr::from_slice(source_mac),
            source_network.cloned(),
            invoke_id,
            provenance,
        ),
    }
}

/// One received segment of a Confirmed-Request, with where it came from.
pub struct Segment<'a> {
    /// The link address it came from.
    pub source_mac: &'a [u8],
    /// The peer's network and address when it came through a router.
    pub source_network: Option<&'a NpduAddress>,
    /// The route an answer to it takes.
    pub route: &'a ResponseRoute,
    /// The segment itself; `segmented` is set.
    pub request: &'a ConfirmedRequest,
}

/// What one segment draws. Every PDU named here goes to the segment's
/// sender along its own reply path, except a [`Receipt::Retired`] one.
#[derive(Debug)]
pub enum Receipt {
    /// Saved; nothing goes back until the window fills or the request ends.
    Saved,
    /// A duplicate within the window, discarded; nothing goes back.
    Discarded,
    /// Send this Segment-ACK, positive or negative.
    Ack(SegmentAck),
    /// Send an Abort with this reason. No transfer is left for the segment.
    Abort(AbortReason),
    /// The segment came through another local route than its transfer's
    /// first: the transfer is over, and its Abort goes back the way the
    /// first segment came. The segment itself is dropped unanswered.
    Retired(Box<Opening>),
    /// The last segment: send `ack`, then execute `request` and answer it
    /// along the opening's route.
    Complete(Box<Completed>),
}

/// Where a transfer's first segment came from: the path its answers and its
/// Abort take.
#[derive(Debug)]
pub struct Opening {
    /// The link address the first segment came from.
    pub source_mac: MacAddr,
    /// The peer's network and address when it came through a router.
    pub source_network: Option<NpduAddress>,
    /// The route an answer takes.
    pub route: ResponseRoute,
    /// The request's invoke ID.
    pub invoke_id: u8,
}

/// A request whose last segment is in.
#[derive(Debug)]
pub struct Completed {
    /// The Segment-ACK for the last segment.
    pub ack: SegmentAck,
    /// The whole request, unsegmented, as if it had come in one APDU.
    pub request: ConfirmedRequest,
    /// Where it came from, and how its answer goes back.
    pub opening: Opening,
}

/// One transfer in progress.
struct Transfer {
    opening: Opening,
    /// The first segment's header, with no service data: the whole
    /// request's.
    header: ConfirmedRequest,
    segments: SegmentReceiver,
    saved_bytes: usize,
    /// When any segment last came: the protocol's segment timer.
    last_activity: Instant,
    /// When a new segment was last saved.
    last_progress: Instant,
    expected_sequence: u8,
    /// The last segment the previous acknowledgment covered.
    initial_sequence: u8,
    /// The last segment saved.
    last_sequence: u8,
    /// Duplicates discarded since the last acknowledgment.
    duplicates: u8,
    window: u8,
    /// Segments saved. The sequence number wraps; this doesn't.
    accepted: usize,
}

impl Transfer {
    /// Whether nothing at all came for longer than `receive_timeout`.
    fn silent(&self, at: Instant, receive_timeout: Duration) -> bool {
        at.saturating_duration_since(self.last_activity) > receive_timeout
    }

    /// Whether either clock has run out.
    fn due(&self, at: Instant, receive_timeout: Duration, limits: Limits) -> bool {
        self.silent(at, receive_timeout)
            || at.saturating_duration_since(self.last_progress) >= limits.progress
    }

    /// The first instant at which it is [due](Self::due). Silence ends a
    /// transfer only once it is strictly longer than `receive_timeout`, so
    /// that is one nanosecond past.
    fn deadline(&self, receive_timeout: Duration, limits: Limits) -> Option<Instant> {
        let silent = self
            .last_activity
            .checked_add(receive_timeout)
            .and_then(|at| at.checked_add(Duration::from_nanos(1)));
        let stalled = self.last_progress.checked_add(limits.progress);
        [silent, stalled].into_iter().flatten().min()
    }

    fn ack(&self, negative: bool, sequence_number: u8) -> SegmentAck {
        SegmentAck {
            negative_ack: negative,
            sent_by_server: true,
            invoke_id: self.opening.invoke_id,
            sequence_number,
            actual_window_size: self.window,
        }
    }
}

/// The limits one table keeps; see the [module docs](self).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    pub(crate) transfers: usize,
    pub(crate) per_peer: usize,
    pub(crate) saved_bytes: usize,
    pub(crate) segments: usize,
    pub(crate) progress: Duration,
}

impl Limits {
    const FIXED: Self = Self {
        transfers: MAX_TRANSFERS,
        per_peer: MAX_TRANSFERS_PER_PEER,
        saved_bytes: MAX_SAVED_BYTES,
        segments: MAX_SEGMENTS,
        progress: PROGRESS_TIMEOUT,
    };
}

/// A transfer [`SegmentedRequests::expire`] ended with an Abort (OTHER), to
/// send along its opening's route.
pub type Expired = Opening;

/// Every segmented Confirmed-Request one role is reassembling; see the
/// [module docs](self).
pub struct SegmentedRequests {
    transfers: HashMap<TransferKey, Transfer>,
    saved_bytes: usize,
    /// Four segment timeouts: silence past this ends a transfer.
    receive_timeout: Duration,
    limits: Limits,
}

impl SegmentedRequests {
    /// An empty table whose transfers end after `segment_timeout` four times
    /// over with nothing heard (Clause 5.4.5.2).
    pub fn new(segment_timeout: Duration) -> Self {
        Self::with_limits(segment_timeout, Limits::FIXED)
    }

    /// Take at most `segments` segments in one request, the count the role
    /// states it accepts, where that is fewer than [`MAX_SEGMENTS`]; a
    /// request with more ends with BUFFER_OVERFLOW. At least one.
    pub fn with_max_segments(mut self, segments: usize) -> Self {
        self.limits.segments = segments.clamp(1, MAX_SEGMENTS);
        self
    }

    pub(crate) fn with_limits(segment_timeout: Duration, limits: Limits) -> Self {
        Self {
            transfers: HashMap::new(),
            saved_bytes: 0,
            receive_timeout: segment_timeout.saturating_mul(4),
            limits,
        }
    }

    /// Transfers in progress.
    #[inline]
    pub fn len(&self) -> usize {
        self.transfers.len()
    }

    /// Whether no transfer is in progress.
    ///
    /// Inline: the full server asks it twice for every APDU its dispatch
    /// loop takes, a request's plain path among them (#2742).
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.transfers.is_empty()
    }

    /// Saved segment bytes across every transfer.
    #[inline]
    pub fn saved_bytes(&self) -> usize {
        self.saved_bytes
    }

    /// Whether a transfer is open for segments from `source_mac` (and
    /// `source_network`, behind a router) with `invoke_id`, in the trust
    /// context `provenance`. A segment with none either opens one or draws
    /// an Abort; the full server asks first whether it repeats a request
    /// already whole (#2751).
    pub fn is_open(
        &self,
        source_mac: &[u8],
        source_network: Option<&NpduAddress>,
        invoke_id: u8,
        provenance: TransportProvenance,
    ) -> bool {
        let key = transfer_key(source_mac, source_network, invoke_id, provenance);
        self.transfers.contains_key(&key)
    }

    /// End every transfer, without a word.
    pub fn clear(&mut self) {
        self.transfers.clear();
        self.saved_bytes = 0;
    }

    /// Take in one segment at `now`; see [`Receipt`] for what it draws.
    pub fn receive(&mut self, segment: Segment<'_>, now: Instant) -> Receipt {
        let request = segment.request;
        let provenance = segment.route.provenance();
        let key = transfer_key(
            segment.source_mac,
            segment.source_network,
            request.invoke_id,
            provenance,
        );
        if let Some(conflict) = self.provenance_conflict(&key) {
            self.remove(&conflict);
            return Receipt::Abort(AbortReason::INVALID_APDU_IN_THIS_STATE);
        }
        let sequence = request.sequence_number.unwrap_or(0);
        let Some(transfer) = self.transfers.get(&key) else {
            return self.open(key, segment, now);
        };
        if !transfer.opening.route.same_origin(segment.route) {
            let transfer = self.remove(&key).expect("transfer looked up above");
            return Receipt::Retired(Box::new(transfer.opening));
        }
        if request.service_choice != transfer.header.service_choice {
            self.remove(&key);
            return Receipt::Abort(AbortReason::INVALID_APDU_IN_THIS_STATE);
        }
        self.next_segment(key, sequence, request, now)
    }

    /// End the transfers a requester's Abort (server bit clear) names. One
    /// from a direct peer ends only its own; any other ends the transfer
    /// under that peer and invoke ID in every context but a direct one.
    pub fn abort(
        &mut self,
        source_mac: &[u8],
        source_network: Option<&NpduAddress>,
        invoke_id: u8,
        provenance: TransportProvenance,
    ) {
        for key in self.named(source_mac, source_network, invoke_id, provenance) {
            self.remove(&key);
        }
    }

    /// The transfers a peer names with an invoke ID: a direct peer its own
    /// one only, any other peer those in every context but a direct one.
    fn named(
        &self,
        source_mac: &[u8],
        source_network: Option<&NpduAddress>,
        invoke_id: u8,
        provenance: TransportProvenance,
    ) -> Vec<TransferKey> {
        let key = transfer_key(source_mac, source_network, invoke_id, provenance);
        if key.3.is_direct_peer() {
            return vec![key];
        }
        self.transfers
            .keys()
            .filter(|other| same_transfer_elsewhere(other, &key))
            .cloned()
            .collect()
    }

    /// Move both clocks of a transfer on by `held`, the time the link took to
    /// send the Segment-ACK that [`receive`](Self::receive) just drew for it,
    /// so that they stand still meanwhile. Nothing happens when no transfer
    /// is open under that key.
    ///
    /// They are moved on, not set to the time of the send: a negative
    /// Segment-ACK is no progress, and a requester that repeats itself must
    /// not start those [`PROGRESS_TIMEOUT`] again with each one.
    pub fn resume(
        &mut self,
        source_mac: &[u8],
        source_network: Option<&NpduAddress>,
        invoke_id: u8,
        provenance: TransportProvenance,
        held: Duration,
    ) {
        let key = transfer_key(source_mac, source_network, invoke_id, provenance);
        if let Some(transfer) = self.transfers.get_mut(&key) {
            for clock in [&mut transfer.last_activity, &mut transfer.last_progress] {
                *clock = clock.checked_add(held).unwrap_or(*clock);
            }
        }
    }

    /// End, without a word, what is due at `at` of the transfers a first
    /// segment names: a requester that uses the invoke ID again has given the
    /// old request up, and would take an Abort for it as the new one's. The
    /// caller asks this for a first segment only: before it ends the other
    /// transfers that are due, and, if it sent Aborts for those, again right
    /// before [`make_room`](Self::make_room), since a link may have held them
    /// until this transfer was due too.
    ///
    /// A transfer that isn't due stays, with its saved segments: the first
    /// segment is then a repeat, and [`receive`](Self::receive) answers it as
    /// one. The transfers named are those [`abort`](Self::abort) ends.
    pub fn forget_due(
        &mut self,
        source_mac: &[u8],
        source_network: Option<&NpduAddress>,
        invoke_id: u8,
        provenance: TransportProvenance,
        at: Instant,
    ) {
        for key in self.named(source_mac, source_network, invoke_id, provenance) {
            let due = self
                .transfers
                .get(&key)
                .is_some_and(|transfer| transfer.due(at, self.receive_timeout, self.limits));
            if due {
                self.remove(&key);
            }
        }
    }

    /// End the transfers due at `now` that keep a limit from taking `segment`,
    /// and hand back those to send an Abort (OTHER), as
    /// [`expire`](Self::expire) does. Ask it right before
    /// [`receive`](Self::receive), at the same `now`.
    ///
    /// Only what the limit needs gone ends: the transfers of the segment's own
    /// peer first, the longest due first among them, then those of others, the
    /// longest due first. The limit per peer needs only the peer's own gone.
    /// The segment's own transfer never ends. Nothing ends when no limit is in
    /// the way, when the segment isn't saved for another reason, or when it
    /// wouldn't fit even so.
    pub fn make_room(&mut self, segment: &Segment<'_>, now: Instant) -> Vec<Expired> {
        let provenance = segment.route.provenance();
        let request = segment.request;
        let key = transfer_key(
            segment.source_mac,
            segment.source_network,
            request.invoke_id,
            provenance,
        );
        let (receive_timeout, limits) = (self.receive_timeout, self.limits);
        let opens = usize::from(!self.transfers.contains_key(&key));
        let bytes = request.service_request.len();
        let fits = |(open, from_peer, saved): (usize, usize, usize)| {
            open + opens <= limits.transfers
                && from_peer + opens <= limits.per_peer
                && saved.saturating_add(bytes) <= limits.saved_bytes
        };
        // Without a look at each transfer: one peer has at most all of them,
        // and a segment of an open transfer takes no place.
        let open = self.transfers.len();
        if fits((open, open * opens, self.saved_bytes)) || !self.saves(&key, segment) {
            return Vec::new();
        }
        // The peer as `open` counts it.
        let from_peer = |other: &TransferKey| usize::from(other.0 == key.0 && other.1 == key.1);
        let mut left = (
            open,
            self.transfers.keys().map(from_peer).sum(),
            self.saved_bytes,
        );
        if fits(left) {
            return Vec::new();
        }
        let mut due: Vec<(Option<Instant>, TransferKey)> = Vec::new();
        for (other, transfer) in &self.transfers {
            if *other != key && transfer.due(now, receive_timeout, limits) {
                left.0 -= 1;
                left.1 -= from_peer(other);
                left.2 -= transfer.saved_bytes;
                due.push((transfer.deadline(receive_timeout, limits), other.clone()));
            }
        }
        if !fits(left) {
            return Vec::new();
        }
        // With all of them gone it fits. Each that it still fits with stays:
        // those of other peers are asked first, then the peer's own, and of
        // each the last to fall due first.
        due.sort_by_key(|(deadline, other)| (from_peer(other), std::cmp::Reverse(*deadline)));
        let mut ended = Vec::new();
        for (_, other) in due {
            let saved = self.transfers[&other].saved_bytes;
            let with = (left.0 + 1, left.1 + from_peer(&other), left.2 + saved);
            if fits(with) {
                left = with;
            } else if let Some(transfer) = self.remove(&other)
                && !transfer.silent(now, receive_timeout)
            {
                ended.push(transfer.opening);
            }
        }
        ended
    }

    /// Whether [`receive`](Self::receive) saves `segment`, if the limits on
    /// what is open and saved let it.
    fn saves(&self, key: &TransferKey, segment: &Segment<'_>) -> bool {
        let request = segment.request;
        let sequence = request.sequence_number.unwrap_or(0);
        if request.service_request.len() > MAX_SEGMENT_DATA
            || self.provenance_conflict(key).is_some()
        {
            return false;
        }
        match self.transfers.get(key) {
            Some(transfer) => {
                transfer.opening.route.same_origin(segment.route)
                    && request.service_choice == transfer.header.service_choice
                    && sequence == transfer.expected_sequence
                    && transfer.accepted < self.limits.segments
            }
            None => sequence == 0 && WINDOWS.contains(&request.proposed_window_size.unwrap_or(0)),
        }
    }

    /// End every transfer due at `now`: one silent for four segment
    /// timeouts without a word, one without progress for
    /// [`PROGRESS_TIMEOUT`] with an Abort (OTHER) to send. The first wins
    /// when both are due.
    pub fn expire(&mut self, now: Instant) -> Vec<Expired> {
        let (receive_timeout, limits) = (self.receive_timeout, self.limits);
        let mut expired = Vec::new();
        let mut freed = 0usize;
        self.transfers.retain(|_, transfer| {
            if transfer.silent(now, receive_timeout) {
                freed += transfer.saved_bytes;
                return false;
            }
            if transfer.due(now, receive_timeout, limits) {
                freed += transfer.saved_bytes;
                expired.push(Opening {
                    source_mac: transfer.opening.source_mac.clone(),
                    source_network: transfer.opening.source_network.clone(),
                    route: transfer.opening.route.clone(),
                    invoke_id: transfer.opening.invoke_id,
                });
                return false;
            }
            true
        });
        self.saved_bytes -= freed;
        expired
    }

    /// When [`expire`](Self::expire) next has work, if any transfer is in
    /// progress.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.transfers
            .values()
            .filter_map(|transfer| transfer.deadline(self.receive_timeout, self.limits))
            .min()
    }

    /// A transfer under the same peer and invoke ID in another trust context
    /// that isn't a direct one. A direct peer's transfers are its own.
    fn provenance_conflict(&self, key: &TransferKey) -> Option<TransferKey> {
        if key.3.is_direct_peer() {
            return None;
        }
        self.transfers
            .keys()
            .find(|other| same_transfer_elsewhere(other, key) && other.3 != key.3)
            .cloned()
    }

    fn open(&mut self, key: TransferKey, segment: Segment<'_>, now: Instant) -> Receipt {
        let request = segment.request;
        if request.sequence_number.unwrap_or(0) != 0 {
            return Receipt::Abort(AbortReason::INVALID_APDU_IN_THIS_STATE);
        }
        let window = request.proposed_window_size.unwrap_or(0);
        if !WINDOWS.contains(&window) {
            return Receipt::Abort(AbortReason::WINDOW_SIZE_OUT_OF_RANGE);
        }
        if self.transfers.len() >= self.limits.transfers {
            return Receipt::Abort(AbortReason::BUFFER_OVERFLOW);
        }
        let from_peer = self
            .transfers
            .keys()
            .filter(|other| other.0 == key.0 && other.1 == key.1)
            .count();
        if from_peer >= self.limits.per_peer {
            return Receipt::Abort(AbortReason::OUT_OF_RESOURCES);
        }
        let mut transfer = Transfer {
            opening: Opening {
                source_mac: MacAddr::from_slice(segment.source_mac),
                source_network: segment.source_network.cloned(),
                route: segment.route.clone(),
                invoke_id: request.invoke_id,
            },
            header: ConfirmedRequest {
                segmented: false,
                more_follows: false,
                segmented_response_accepted: request.segmented_response_accepted,
                max_segments: request.max_segments,
                max_apdu_length: request.max_apdu_length,
                invoke_id: request.invoke_id,
                sequence_number: None,
                proposed_window_size: None,
                service_choice: request.service_choice,
                service_request: Bytes::new(),
            },
            segments: SegmentReceiver::new(),
            saved_bytes: 0,
            last_activity: now,
            last_progress: now,
            expected_sequence: 1,
            initial_sequence: 0,
            last_sequence: 0,
            duplicates: 0,
            window,
            accepted: 0,
        };
        if save(
            &mut self.saved_bytes,
            &self.limits,
            &mut transfer,
            0,
            request,
        )
        .is_err()
        {
            return Receipt::Abort(AbortReason::BUFFER_OVERFLOW);
        }
        let ack = transfer.ack(false, 0);
        if !request.more_follows {
            return self.complete(transfer, ack);
        }
        self.transfers.insert(key, transfer);
        Receipt::Ack(ack)
    }

    fn next_segment(
        &mut self,
        key: TransferKey,
        sequence: u8,
        request: &ConfirmedRequest,
        now: Instant,
    ) -> Receipt {
        let Self {
            transfers,
            saved_bytes,
            limits,
            ..
        } = self;
        let transfer = transfers.get_mut(&key).expect("caller found it");
        // Any segment restarts the segment timer, a duplicate or a gap too.
        transfer.last_activity = now;
        if sequence != transfer.expected_sequence {
            let duplicate =
                duplicate_in_window(sequence, transfer.initial_sequence, transfer.last_sequence);
            if duplicate && transfer.duplicates < transfer.window {
                transfer.duplicates += 1;
                return Receipt::Discarded;
            }
            // Too many duplicates, or a gap: ask again from the segment
            // after the last one saved.
            transfer.initial_sequence = transfer.last_sequence;
            transfer.duplicates = 0;
            return Receipt::Ack(transfer.ack(true, transfer.last_sequence));
        }
        // Only a new segment in order counts against the cap: a
        // retransmission is discarded above, never punished.
        if transfer.accepted >= limits.segments
            || save(saved_bytes, limits, transfer, sequence, request).is_err()
        {
            self.remove(&key);
            return Receipt::Abort(AbortReason::BUFFER_OVERFLOW);
        }
        transfer.last_progress = now;
        transfer.expected_sequence = sequence.wrapping_add(1);
        transfer.last_sequence = sequence;
        let ack = transfer.ack(false, sequence);
        if !request.more_follows {
            let transfer = transfers.remove(&key).expect("caller found it");
            return self.complete(transfer, ack);
        }
        if sequence == transfer.initial_sequence.wrapping_add(transfer.window) {
            transfer.initial_sequence = sequence;
            transfer.duplicates = 0;
            return Receipt::Ack(ack);
        }
        Receipt::Saved
    }

    /// Hand back the whole request of a transfer already out of the table,
    /// and give its bytes back to the budget.
    fn complete(&mut self, transfer: Transfer, ack: SegmentAck) -> Receipt {
        self.saved_bytes -= transfer.saved_bytes;
        // Saved strictly in order and at most MAX_SEGMENTS of them, so every
        // segment up to the count is there.
        let Ok(data) = transfer.segments.reassemble(transfer.accepted) else {
            return Receipt::Abort(AbortReason::OTHER);
        };
        Receipt::Complete(Box::new(Completed {
            ack,
            request: ConfirmedRequest {
                service_request: Bytes::from(data),
                ..transfer.header
            },
            opening: transfer.opening,
        }))
    }

    fn remove(&mut self, key: &TransferKey) -> Option<Transfer> {
        let transfer = self.transfers.remove(key)?;
        self.saved_bytes -= transfer.saved_bytes;
        Some(transfer)
    }
}

/// Save one new segment of `request` in `transfer`, charged against the
/// table's byte budget `saved`. A copy is kept, so a small segment doesn't
/// hold the buffer it came in.
fn save(
    saved: &mut usize,
    limits: &Limits,
    transfer: &mut Transfer,
    sequence: u8,
    request: &ConfirmedRequest,
) -> Result<(), ()> {
    let data = &request.service_request;
    let total = saved.checked_add(data.len()).ok_or(())?;
    if total > limits.saved_bytes {
        return Err(());
    }
    transfer
        .segments
        .receive(sequence, Bytes::copy_from_slice(data))
        .map_err(|_| ())?;
    *saved = total;
    transfer.saved_bytes += data.len();
    transfer.accepted += 1;
    Ok(())
}

/// Whether `other` is a transfer under `key`'s peer and invoke ID in a
/// context that isn't a direct one.
fn same_transfer_elsewhere(other: &TransferKey, key: &TransferKey) -> bool {
    !other.3.is_direct_peer() && other.0 == key.0 && other.1 == key.1 && other.2 == key.2
}

#[cfg(test)]
#[path = "segmented_request_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "segmented_request_origin_tests.rs"]
mod origin_tests;
