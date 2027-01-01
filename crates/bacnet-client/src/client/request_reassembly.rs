//! The segmented confirmed requests the client executes (#2646).
//!
//! A client executes three confirmed services: ConfirmedCOVNotification,
//! ConfirmedCOVNotificationMultiple and ConfirmedEventNotification (beside a
//! server role, the COV notifications only). A notifier may send any of them
//! as segments, a COV-multiple with many values most of all. When the client
//! receives segments ([`ClientConfig::segmentation`]), it reassembles a
//! segmented request on the answering side's rules ([`SegmentedRequests`],
//! the full server's) and then answers it as one that came whole: it
//! executes a notification (the same decoding, publishing and answer), and
//! rejects any other service as unrecognized, as it does an unsegmented one
//! (Clause 18.9). A peer that segments to a device declaring segmented
//! receive is never told that it can't. A client that takes no segments
//! answers the first segment with an Abort (SEGMENTATION_NOT_SUPPORTED).
//!
//! # Where it runs
//!
//! In a task of its own, the reassembly task, which the first segment
//! starts and which owns the table and its timers. The dispatch task meets a
//! segment, and a requester's Abort, only in the two branches of
//! `dispatch_apdu` that always took them (the segment's Abort, the Abort it
//! ignored): their bodies hand the PDU over, out of line and without
//! waiting, and nothing else in the dispatch task changed. A request's plain
//! path is the dev path, instruction for instruction (#2646 review: a shape
//! that grew `dispatch_apdu` or its loop cost every answer 11 to 32
//! instructions).
//!
//! The hand-over is one bounded queue, so a transfer's segments and a
//! requester's Abort reach the table in the order the client received
//! them. A full queue drops what doesn't fit, counts it and answers nothing;
//! a dropped segment is logged.
//! A dropped segment comes again once its sender's segment timer runs out.
//! An Abort for it could name a request that is then delivered all the same,
//! as a repeat finds its transfer's other segments still in the queue
//! (#3257). The transfer a dropped Abort names ends by its timer.
//!
//! # Whose time is up
//!
//! The task waits for each of its sends, and a link may hold one for longer
//! than a transfer may stay silent (it looks up an address, or connects).
//! What came meanwhile is in the queue, so the queue goes before the
//! timers, and a segment brings along when it was handed over. The task
//! first ends every transfer that was due by then, and only then takes the
//! segment (#3257). So
//!
//! - a segment that came in time counts, however late the task takes it;
//! - one peer's segments don't hold back the end of another's transfer:
//!   only those that came before it was due go first;
//! - the timers themselves run once the queue is empty.
//!
//! A segment restarts its own transfer's clocks when the task takes it, not
//! when it came: the peer can't go on before the Segment-ACK leaves, so the
//! wait in the queue isn't held against it. Nor is the time the link holds
//! that Segment-ACK itself: the clocks stand still meanwhile (#3277). One
//! other wait still is. The dispatch task sends too, so a segment may wait
//! before it is handed over, and the link notes no time for it.
//!
//! An Abort brings no time along: its requester has given up and may already
//! use the invoke ID for another request, which an Abort for the old one
//! would end. For the same reason, a first segment ends its own transfer
//! without a word if that is due (#3277). Due means now, when the task takes
//! the segment, not when it came: a new request joined to the old transfer
//! would mix the two. In a transfer that isn't due the segment is a repeat,
//! and what is saved stays.
//!
//! A transfer that is over by the time now, but wasn't when the segment at
//! hand came, still has its place. When a limit would refuse the segment for
//! it, it ends first, with its Abort: only as many of them as the segment
//! needs gone, the requester's own before those of others, and of each the
//! longest due first (#3277). A requester that has already used the invoke ID
//! of such a transfer again, in a first segment further back in the queue,
//! hears that Abort before its new request is taken.
//!
//! The Aborts of transfers that end go out one after another, up to
//! [`MAX_TRANSFERS`](bacnet_endpoint_core::segmented_request::MAX_TRANSFERS)
//! of them, and what the queue holds waits for them.
//!
//! The client's transaction table keeps the queue's sender and the task's
//! abort handle and shared join. The task holds the network layer weakly,
//! so it never keeps the link up, and it ends when the client stops (every
//! stop waits for it, #2637), when the client is dropped, when the node a
//! seated client runs on stops, and when the layer is gone.

use std::sync::Weak;
use std::time::Instant;

use bacnet_endpoint_core::segmented_request::{Opening, Receipt, Segment, SegmentedRequests};
// Tokio's clock, so a paused test steps the timers.
use bacnet_transport::runtime_clock::now;
use bacnet_types::enums::AbortReason;
use tokio::sync::mpsc::error::TrySendError;

use super::dispatch_context::ReplyLink;
use super::lifecycle::OwnedTask;
use super::*;

/// Segments and Aborts waiting for the reassembly task. A burst bigger than
/// this, faster than the task takes it, is dropped and counted.
const QUEUE: usize = 64;

/// What the dispatch task hands the reassembly task.
pub(super) enum Handed {
    /// One segment of a confirmed request, with its reply path.
    Segment {
        source_mac: MacAddr,
        source_network: Option<NpduAddress>,
        reply: InboundReply,
        request: ConfirmedRequestPdu,
        /// When it was handed over. The transfers due by then end first.
        arrived: Instant,
    },
    /// A requester's Abort (server bit clear). It has no time: the transfer
    /// it names ends without a word, due or not.
    Abort {
        source_mac: MacAddr,
        source_network: Option<NpduAddress>,
        invoke_id: u8,
        provenance: TransportProvenance,
    },
}

/// The reassembly task, as the client's transaction table keeps it: its
/// queue, the task (dropping this aborts it) and what the queue dropped.
pub(crate) struct RequestReassembly {
    queue: mpsc::Sender<Handed>,
    /// Joined as the client's other tasks are, so every stop waits for it
    /// (#2637).
    task: Option<OwnedTask>,
    /// Segments and Aborts a full queue dropped.
    pub(crate) full_drops: u64,
    /// For the segments among them. Shared, so that it is logged through
    /// once the transaction table's lock is released.
    pub(crate) full_warning: Arc<WarnThrottle>,
    /// The task's table, for tests to read.
    #[cfg(test)]
    pub(crate) table: Weak<SyncMutex<SegmentedRequests>>,
}

impl RequestReassembly {
    /// A reassembly whose task never takes from `queue`, for a test to
    /// fill it.
    #[cfg(test)]
    pub(super) fn stalled(queue: mpsc::Sender<Handed>) -> Self {
        Self {
            queue,
            task: None,
            full_drops: 0,
            full_warning: Arc::default(),
            table: Weak::new(),
        }
    }

    /// Abort the task, and hand back its join for a stop to wait on: once
    /// it has ended, the table is gone with it.
    pub(super) fn ending(&self) -> Option<OwnedTask> {
        self.abort();
        self.task.clone()
    }

    /// Abort the task, leaving its join here: a seat's close aborts it
    /// this way, and the client's stop then still waits for it to end.
    pub(crate) fn abort(&self) {
        if let Some(task) = &self.task {
            task.abort.abort();
        }
    }
}

impl Drop for RequestReassembly {
    fn drop(&mut self) {
        self.abort();
    }
}

/// What starting the reassembly task and handing it a segment take,
/// borrowed from `dispatch_apdu`.
pub(super) struct HandOff<'a, T: TransportPort + 'static> {
    pub(super) tsm: &'a Arc<SyncMutex<Tsm>>,
    pub(super) link: &'a ReplyLink<'a, T>,
    pub(super) cov_tx: &'a broadcast::Sender<CovEvent>,
    pub(super) event_tx: &'a broadcast::Sender<ReceivedEventNotification>,
    pub(super) policy: &'a ConfirmedCOVNotificationAckPolicy,
    pub(super) limits: ResponseLimits,
}

/// What the reassembly task publishes to and warns through, and where its
/// frames to a network behind a router are noted.
struct Outlets {
    paths: Arc<RoutedPathLimits>,
    cov_tx: broadcast::Sender<CovEvent>,
    event_tx: broadcast::Sender<ReceivedEventNotification>,
    policy: ConfirmedCOVNotificationAckPolicy,
    decode_warning: WarnThrottle,
    response_warning: WarnThrottle,
}

impl<T: TransportPort + 'static> BACnetClient<T> {
    /// The body of `dispatch_apdu`'s branch for a segment of a confirmed
    /// request, when the client receives segments: hand it to the
    /// reassembly task, starting the task on the first one.
    ///
    /// `#[inline]`, so each crate that compiles `dispatch_apdu` compiles
    /// its own copy, and the task's sends share the send path every request
    /// takes; `#[cold]` keeps it out of `dispatch_apdu`. With
    /// `#[inline(never)]` the program used the copy of a crate further up
    /// that also starts a client, which brought a second copy of the B/IP
    /// unicast send: the optimizer stopped inlining the datagram split into
    /// either, about 28 instructions a request (perf-counts runs 45247178797
    /// and 45254404722, #2646).
    #[cold]
    #[inline]
    pub(super) fn hand_off_segment(
        at: HandOff<'_, T>,
        source_mac: &[u8],
        source_network: &Option<NpduAddress>,
        reply: InboundReply,
        request: ConfirmedRequestPdu,
    ) {
        let invoke_id = request.invoke_id;
        let handed = Handed::Segment {
            source_mac: MacAddr::from_slice(source_mac),
            source_network: source_network.clone(),
            reply,
            request,
            arrived: now(),
        };
        let mut tsm = at.tsm.lock();
        let segment_timeout = tsm.segment_timeout();
        let reassembly = tsm
            .request_reassembly
            .get_or_insert_with(|| Box::new(Self::start_reassembly(&at, segment_timeout)));
        match reassembly.queue.try_send(handed) {
            Ok(()) => {}
            // No Abort: the segment may repeat one of a request that is
            // still delivered from the queue (#3257).
            Err(TrySendError::Full(_)) => {
                reassembly.full_drops = reassembly.full_drops.saturating_add(1);
                let warning = Arc::clone(&reassembly.full_warning);
                drop(tsm);
                warn_throttled!(
                    warning,
                    invoke_id,
                    "Dropping a segment of a confirmed request: too many are waiting"
                );
            }
            // The task is gone with the layer; a stopped client's link
            // sends nothing either.
            Err(TrySendError::Closed(_)) => tsm.request_reassembly = None,
        }
    }

    /// The body of `dispatch_apdu`'s branch for an Abort with the server
    /// bit clear: hand it to the reassembly task, if one runs, to end the
    /// transfer it names (Clause 5.4.5.2). It draws nothing back. Inline
    /// and cold for the reason [`Self::hand_off_segment`] gives.
    #[cold]
    #[inline]
    pub(super) fn hand_off_abort(
        tsm: &Arc<SyncMutex<Tsm>>,
        source_mac: &[u8],
        source_network: &Option<NpduAddress>,
        invoke_id: u8,
        provenance: &TransportProvenance,
    ) {
        let mut tsm = tsm.lock();
        let Some(reassembly) = tsm.request_reassembly.as_mut() else {
            return;
        };
        let handed = Handed::Abort {
            source_mac: MacAddr::from_slice(source_mac),
            source_network: source_network.clone(),
            invoke_id,
            provenance: provenance.clone(),
        };
        if reassembly.queue.try_send(handed).is_err() {
            reassembly.full_drops = reassembly.full_drops.saturating_add(1);
        }
    }

    /// Start the reassembly task.
    fn start_reassembly(at: &HandOff<'_, T>, segment_timeout: Duration) -> RequestReassembly {
        let (queue, received) = mpsc::channel(QUEUE);
        let table = SegmentedRequests::new(segment_timeout)
            .with_max_segments(at.limits.max_reassembly_segments);
        let table = Arc::new(SyncMutex::new(table));
        #[cfg(test)]
        let weak = Arc::downgrade(&table);
        let outlets = Outlets {
            paths: Arc::clone(at.link.paths),
            cov_tx: at.cov_tx.clone(),
            event_tx: at.event_tx.clone(),
            policy: Arc::clone(at.policy),
            decode_warning: WarnThrottle::default(),
            response_warning: WarnThrottle::default(),
        };
        let task = tokio::spawn(Self::reassemble(
            Arc::downgrade(at.link.network),
            received,
            table,
            outlets,
        ));
        RequestReassembly {
            queue,
            task: Some(OwnedTask::new(task)),
            full_drops: 0,
            full_warning: Arc::default(),
            #[cfg(test)]
            table: weak,
        }
    }

    /// The reassembly task: take each segment and Abort in turn, and end
    /// each transfer whose time is up, as the [module docs](self) order
    /// them.
    async fn reassemble(
        network: Weak<NetworkLayer<T>>,
        mut queue: mpsc::Receiver<Handed>,
        table: Arc<SyncMutex<SegmentedRequests>>,
        outlets: Outlets,
    ) {
        loop {
            let deadline = table.lock().next_deadline();
            let handed = match deadline {
                Some(at) => {
                    tokio::select! {
                        biased;
                        handed = queue.recv() => handed,
                        () = tokio::time::sleep_until(tokio::time::Instant::from_std(at)) => {
                            let Some(network) = network.upgrade() else {
                                return;
                            };
                            let link = ReplyLink {
                                network: &network,
                                paths: &outlets.paths,
                            };
                            Self::end_due(&link, &table, now()).await;
                            continue;
                        }
                    }
                }
                None => queue.recv().await,
            };
            let Some(handed) = handed else {
                return;
            };
            let Some(network) = network.upgrade() else {
                return;
            };
            let link = ReplyLink {
                network: &network,
                paths: &outlets.paths,
            };
            match handed {
                Handed::Segment {
                    source_mac,
                    source_network,
                    reply,
                    request,
                    arrived,
                } => {
                    // A requester that uses its invoke ID again hears
                    // nothing of the request it gave up (#3277). By the time
                    // now: by `arrived` the old one could still be open, and
                    // the new request would be joined to it.
                    if request.sequence_number.unwrap_or(0) == 0 {
                        table.lock().forget_due(
                            &source_mac,
                            source_network.as_ref(),
                            request.invoke_id,
                            reply.route().provenance(),
                            now(),
                        );
                    }
                    Self::end_due(&link, &table, arrived).await;
                    Self::receive_request_segment(
                        &link,
                        &table,
                        &outlets,
                        &source_mac,
                        &source_network,
                        reply,
                        request,
                    )
                    .await;
                }
                Handed::Abort {
                    source_mac,
                    source_network,
                    invoke_id,
                    provenance,
                } => {
                    debug!(
                        invoke_id,
                        "A requester's Abort ends its request's reassembly"
                    );
                    table
                        .lock()
                        .abort(&source_mac, source_network.as_ref(), invoke_id, provenance);
                }
            }
        }
    }

    /// End the transfers due at `at`, and send the Aborts that takes.
    async fn end_due(link: &ReplyLink<'_, T>, table: &SyncMutex<SegmentedRequests>, at: Instant) {
        let due = table.lock().expire(at);
        for opening in due {
            Self::abort_opening(link, opening, AbortReason::OTHER).await;
        }
    }

    /// Take one segment of a confirmed request, its own clocks at the time
    /// it is taken.
    #[allow(clippy::too_many_arguments)]
    async fn receive_request_segment(
        link: &ReplyLink<'_, T>,
        table: &SyncMutex<SegmentedRequests>,
        outlets: &Outlets,
        source_mac: &[u8],
        source_network: &Option<NpduAddress>,
        reply: InboundReply,
        request: ConfirmedRequestPdu,
    ) {
        let invoke_id = request.invoke_id;
        let provenance = reply.route().provenance();
        let taken = now();
        let (ended, receipt) = {
            let mut table = table.lock();
            // Asked again: its own transfer may have fallen due while the
            // link held the Aborts of others (#3277).
            if request.sequence_number.unwrap_or(0) == 0 {
                table.forget_due(
                    source_mac,
                    source_network.as_ref(),
                    invoke_id,
                    provenance.clone(),
                    taken,
                );
            }
            let segment = Segment {
                source_mac,
                source_network: source_network.as_ref(),
                route: reply.route(),
                request: &request,
            };
            (
                table.make_room(&segment, taken),
                table.receive(segment, taken),
            )
        };
        for opening in ended {
            Self::abort_opening(link, opening, AbortReason::OTHER).await;
        }
        match receipt {
            // On MS/TP the reply sender drops unused, so the link answers
            // with Reply Postponed.
            Receipt::Saved | Receipt::Discarded => {}
            Receipt::Ack(ack) => {
                if ack.negative_ack {
                    warn_throttled!(
                        outlets.response_warning,
                        invoke_id,
                        seq = ack.sequence_number,
                        "Asking again for segments of a confirmed request"
                    );
                }
                Self::send_request_segment_ack(link, source_mac, source_network, reply, ack).await;
                table.lock().resume(
                    source_mac,
                    source_network.as_ref(),
                    invoke_id,
                    provenance,
                    now().saturating_duration_since(taken),
                );
            }
            Receipt::Abort(reason) => {
                warn_throttled!(
                    outlets.response_warning,
                    invoke_id,
                    reason = reason.to_raw(),
                    "Aborting a segmented confirmed request"
                );
                Self::send_server_abort(link, source_mac, source_network, reply, invoke_id, reason)
                    .await;
            }
            Receipt::Retired(opening) => {
                warn_throttled!(
                    outlets.response_warning,
                    invoke_id,
                    "Aborting a segmented confirmed request whose segment changed route"
                );
                Self::abort_opening(link, *opening, AbortReason::INVALID_APDU_IN_THIS_STATE).await;
            }
            Receipt::Complete(done) => {
                Self::send_request_segment_ack(link, source_mac, source_network, reply, done.ack)
                    .await;
                let Opening {
                    source_mac,
                    source_network,
                    route,
                    ..
                } = done.opening;
                let request = done.request;
                debug!(
                    invoke_id,
                    service = request.service_choice.to_raw(),
                    bytes = request.service_request.len(),
                    "Reassembled a segmented confirmed request"
                );
                // Its answer goes back the way its first segment came.
                let answer = InboundReply::new(route, None);
                if request.service_choice == ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION
                    || request.service_choice
                        == ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION_MULTIPLE
                {
                    Self::receive_confirmed_cov_notification(
                        link,
                        &outlets.cov_tx,
                        &outlets.policy,
                        &source_mac,
                        &source_network,
                        answer,
                        request,
                        &outlets.decode_warning,
                    )
                    .await;
                } else if request.service_choice
                    == ConfirmedServiceChoice::CONFIRMED_EVENT_NOTIFICATION
                {
                    Self::receive_confirmed_event_notification(
                        link,
                        &outlets.event_tx,
                        &source_mac,
                        &source_network,
                        answer,
                        request,
                        &outlets.decode_warning,
                    )
                    .await;
                } else {
                    Self::send_confirmed_request_reject(
                        link,
                        &source_mac,
                        &source_network,
                        answer,
                        invoke_id,
                        RejectReason::UNRECOGNIZED_SERVICE,
                    )
                    .await;
                }
            }
        }
    }

    /// Send a Segment-ACK for a request segment, server bit set: here the
    /// client is the side that answers.
    async fn send_request_segment_ack(
        link: &ReplyLink<'_, T>,
        source_mac: &[u8],
        source_network: &Option<NpduAddress>,
        reply: InboundReply,
        ack: SegmentAckPdu,
    ) {
        let mut buf = BytesMut::with_capacity(4);
        if let Err(e) = encode_apdu(&mut buf, &Apdu::SegmentAck(ack)) {
            warn!(error = %e, "Failed to encode a request's SegmentAck");
            return;
        }
        if let Err(e) =
            Self::send_received_reply_apdu(link, &buf, source_mac, source_network, reply).await
        {
            warn!(error = %e, "Failed to send a request's SegmentAck");
        }
    }

    /// Abort a transfer along the path its first segment came by.
    async fn abort_opening(link: &ReplyLink<'_, T>, opening: Opening, reason: AbortReason) {
        let Opening {
            source_mac,
            source_network,
            route,
            invoke_id,
        } = opening;
        Self::send_server_abort(
            link,
            &source_mac,
            &source_network,
            InboundReply::new(route, None),
            invoke_id,
            reason,
        )
        .await;
    }
}

#[cfg(test)]
#[path = "request_reassembly_tests.rs"]
mod tests;
