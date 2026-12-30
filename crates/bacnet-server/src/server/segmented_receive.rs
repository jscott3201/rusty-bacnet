//! The server's side of a segmented confirmed request (Clause 5.4.5): the
//! dispatch loop's branches for a segment, a requester's Abort and the
//! reassembly timers, over the shared receiver
//! [`SegmentedRequests`](bacnet_endpoint_core::segmented_request) (#2742).
//!
//! The dispatch loop owns the table and drives it inline: no task, no lock.
//! Its limits are the receiver's fixed ones (128 transfers, 16 from one peer,
//! 4 MiB of saved segments, 256 segments, the 16 s no-progress Abort and the
//! silent end past four segment timeouts). The server takes up to the
//! sequence space whatever its Device states as Max_Segments_Accepted: more
//! than it states is permissive, while a 257th segment would land on segment
//! zero's slot.

use super::held_turns::{self, HeldTurns};
use super::notification_transactions::NotificationTransactions;
use super::request_tasks::{IdleReap, RequestTasks};
use super::server_seat::Apdus;
use super::*;
use bacnet_endpoint_core::segmented_request::{Opening, Receipt, Segment, SegmentedRequests};
use bacnet_network::layer::ReceivedApdu;
use bacnet_network::response_route::ResponseRoute;

impl<T: TransportPort + 'static> BACnetServer<T> {
    /// Send an Abort (OTHER) along each expired transfer's opening route; a
    /// failed send leaves the rest to go.
    pub(super) async fn abort_expired(network: &Arc<NetworkLayer<T>>, expired: Vec<Opening>) {
        for opening in expired {
            Self::abort_opening(network, &opening, AbortReason::OTHER).await;
        }
    }

    /// The body of the dispatch loop's branch for a segment of a confirmed
    /// request: take it into `receivers` and send what it draws, along the
    /// segment's own path. A whole request goes on to `dispatch` with the
    /// last segment's envelope and its transfer's opening route, so its
    /// answer goes back the way the first segment came.
    ///
    /// `#[inline]`, so each crate that compiles the dispatch loop compiles
    /// its own copy, and `#[cold]`, so the loop's plain path is laid out
    /// without it: an `#[inline(never)]` generic hand-off cost the client's
    /// plain requests about 28 instructions each in #2646, by bringing in
    /// another crate's copy of the B/IP send path.
    #[cold]
    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn receive_request_segment(
        network: &Arc<NetworkLayer<T>>,
        dispatch_context: &DispatchContext<T>,
        config: &ServerConfig,
        receivers: &mut SegmentedRequests,
        warning: &WarnThrottle,
        source_mac: &MacAddr,
        request: &ConfirmedRequestPdu,
        mut received: ReceivedApdu,
    ) {
        let invoke_id = request.invoke_id;
        let route = received.response_route();
        // A device that takes no segments answers the first one it meets
        // with this Abort and keeps nothing (Clause 5.4.5.1), so its table
        // stays empty.
        let segmentation = config.device.segmentation();
        if segmentation != Segmentation::SEGMENTED_BOTH
            && segmentation != Segmentation::SEGMENTED_RECEIVE
        {
            Self::send_server_abort(
                network,
                source_mac,
                received.source_network.as_ref(),
                &route,
                invoke_id,
                AbortReason::SEGMENTATION_NOT_SUPPORTED,
            )
            .await;
            return;
        }
        let taken = held_turns::now();
        // Asked again: the Aborts of other transfers may have gone out since
        // `due_before`, and its own may have fallen due while the link held
        // them (#3277). Nothing below waits before `receive`.
        if request.sequence_number.unwrap_or(0) == 0 {
            receivers.forget_due(
                source_mac,
                received.source_network.as_ref(),
                invoke_id,
                received.provenance.clone(),
                taken,
            );
        }
        // A segment of a request already whole and still executing is
        // acknowledged again (Clause 5.4.5.3, #2751); while its answer goes
        // out in segments, a segment zero opens a transfer (#2770).
        if !receivers.is_open(
            source_mac,
            received.source_network.as_ref(),
            invoke_id,
            received.provenance.clone(),
        ) && let Some((sequence_number, actual_window_size)) =
            dispatch_context.confirmed_request_tracker.repeated_segment(
                source_mac,
                received.source_network.as_ref(),
                &received.provenance,
                &route,
                invoke_id,
                request.sequence_number.unwrap_or(0) == 0,
            )
        {
            debug!(
                invoke_id,
                seq = request.sequence_number,
                "Acknowledging again a segment of a request still executing"
            );
            let ack = SegmentAckPdu {
                negative_ack: false,
                sent_by_server: true,
                invoke_id,
                sequence_number,
                actual_window_size,
            };
            let source_network = received.source_network.as_ref();
            Self::send_request_segment_ack(network, source_mac, source_network, &route, ack).await;
            return;
        }
        let segment = Segment {
            source_mac,
            source_network: received.source_network.as_ref(),
            route: &route,
            request,
        };
        let ended = receivers.make_room(&segment, taken);
        let receipt = receivers.receive(segment, taken);
        if !ended.is_empty() {
            Box::pin(Self::abort_expired(network, ended)).await;
        }
        match receipt {
            Receipt::Saved => {}
            Receipt::Discarded => {
                debug!(
                    invoke_id,
                    seq = request.sequence_number,
                    "Discarding a duplicate segment"
                );
            }
            Receipt::Ack(ack) => {
                if ack.negative_ack {
                    warn_throttled!(
                        warning,
                        invoke_id,
                        seq = ack.sequence_number,
                        "Asking again for segments of a confirmed request"
                    );
                }
                Self::send_request_segment_ack(
                    network,
                    source_mac,
                    received.source_network.as_ref(),
                    &route,
                    ack,
                )
                .await;
                // Its clocks stand still until the acknowledgement is out,
                // however long the link held it: the requester can't go on
                // before (#3277).
                receivers.resume(
                    source_mac,
                    received.source_network.as_ref(),
                    invoke_id,
                    received.provenance.clone(),
                    held_turns::now().saturating_duration_since(taken),
                );
            }
            Receipt::Abort(reason) => {
                warn_throttled!(
                    warning,
                    invoke_id,
                    reason = reason.to_raw(),
                    "Aborting a segmented confirmed request"
                );
                Self::send_server_abort(
                    network,
                    source_mac,
                    received.source_network.as_ref(),
                    &route,
                    invoke_id,
                    reason,
                )
                .await;
            }
            Receipt::Retired(opening) => {
                warn_throttled!(
                    warning,
                    invoke_id,
                    "Aborting a segmented confirmed request whose segment changed route"
                );
                Self::abort_opening(network, &opening, AbortReason::INVALID_APDU_IN_THIS_STATE)
                    .await;
            }
            Receipt::Complete(done) => {
                // On a node, the client hears the whole request where it
                // hears a copy of one that comes whole, as with a
                // ConfirmedEventNotification (#2743). Handed on before
                // anything is sent, so it is in the client's queue before
                // the answer can draw the requester's next notification;
                // it never waits.
                if let Some(copies) = &dispatch_context.services.client_copies {
                    copies.reassembled(&received, &done.request);
                }
                let (last_sequence, window) =
                    (done.ack.sequence_number, done.ack.actual_window_size);
                Self::send_request_segment_ack(
                    network,
                    source_mac,
                    received.source_network.as_ref(),
                    &route,
                    done.ack,
                )
                .await;
                debug!(
                    invoke_id,
                    payload_len = done.request.service_request.len(),
                    "Reassembled segmented ConfirmedRequest"
                );
                let source_network = received.source_network.clone();
                let provenance = received.provenance.clone();
                let opening = done.opening.route.clone();
                received.set_response_route(done.opening.route);
                let tracker = &dispatch_context.confirmed_request_tracker;
                let admission = tracker.next_admission();
                // On the heap: the loop holds this future in its own state,
                // which this branch's notes would otherwise grow.
                Box::pin(Self::dispatch(
                    dispatch_context,
                    source_mac,
                    Apdu::ConfirmedRequest(done.request),
                    received,
                ))
                .await;
                // Pending now as `admission`, unless already answered or
                // never admitted (then nothing is noted and a repeat draws
                // an Abort, as in IDLE).
                tracker.note_segmented(
                    admission,
                    source_mac,
                    source_network.as_ref(),
                    provenance,
                    opening,
                    invoke_id,
                    last_sequence,
                    window,
                );
            }
        }
    }

    /// Send a Segment-ACK for a request's segment, along `route`.
    async fn send_request_segment_ack(
        network: &Arc<NetworkLayer<T>>,
        source_mac: &MacAddr,
        source_network: Option<&NpduAddress>,
        route: &ResponseRoute,
        ack: SegmentAckPdu,
    ) {
        let mut buf = BytesMut::new();
        encode_apdu(&mut buf, &Apdu::SegmentAck(ack)).expect("valid APDU encoding");
        if let Err(e) =
            Self::send_confirmed_response_apdu(network, &buf, source_mac, source_network, route)
                .await
        {
            warn!(
                error = %e,
                "Failed to send SegmentAck for segmented request"
            );
        }
    }

    /// Abort a transfer along the route its first segment came by.
    async fn abort_opening(network: &Arc<NetworkLayer<T>>, opening: &Opening, reason: AbortReason) {
        Self::send_server_abort(
            network,
            &opening.source_mac,
            opening.source_network.as_ref(),
            &opening.route,
            opening.invoke_id,
            reason,
        )
        .await;
    }

    /// Send a `'server' = TRUE` Abort back along the request's path.
    ///
    /// Every Abort this dispatch loop originates answers a client's
    /// request, so the flag is always TRUE (Clause 20.1.9.1).
    pub(super) async fn send_server_abort(
        network: &Arc<NetworkLayer<T>>,
        source_mac: &MacAddr,
        source_network: Option<&NpduAddress>,
        route: &ResponseRoute,
        invoke_id: u8,
        abort_reason: AbortReason,
    ) {
        let abort_pdu = Apdu::Abort(AbortPdu {
            sent_by_server: true,
            invoke_id,
            abort_reason,
        });
        let mut abort_buf = BytesMut::new();
        encode_apdu(&mut abort_buf, &abort_pdu).expect("valid APDU encoding");
        if let Err(e) = Self::send_confirmed_response_apdu(
            network,
            &abort_buf,
            source_mac,
            source_network,
            route,
        )
        .await
        {
            warn!(error = %e, reason = abort_reason.to_raw(), "Failed to send Abort");
        }
    }
}

/// Check the Device's segment timeout (Tseg) before any network I/O: four of
/// them, the silence that ends a transfer, must be a representable deadline.
pub(super) fn validate_segment_timeout(config: &ServerConfig) -> Result<Duration, Error> {
    config.device.validate()?;
    let segment_timeout = Duration::from_millis(config.device.apdu_segment_timeout_ms());
    let milliseconds = config
        .device
        .apdu_segment_timeout_ms()
        .checked_mul(4)
        .ok_or(Error::invalid_config(
            "receive segment timeout overflows milliseconds",
        ))?;
    let receive_timeout = Duration::from_millis(milliseconds);
    runtime_clock::now()
        .checked_add(receive_timeout)
        .and_then(|deadline| deadline.checked_add(Duration::from_nanos(1)))
        .ok_or(Error::invalid_config(
            "receive segment deadline is not representable",
        ))?;
    Ok(segment_timeout)
}

/// Sleep until the table's next deadline; forever with none.
async fn wait_receive_deadline(receivers: &SegmentedRequests) {
    match receivers.next_deadline() {
        Some(deadline) => tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await,
        None => std::future::pending().await,
    }
}

/// What the dispatch loop lends for one wait while a transfer is open.
///
/// The loop has its own, shorter wait for when none is, and lays this one out
/// on the heap: a request that comes with no transfer open pays for nothing
/// here (#1978 item 6). Ingress is open here, since its end clears the table.
pub(super) struct WhileOpen<'a, T: TransportPort + 'static, A> {
    pub(super) network: &'a Arc<NetworkLayer<T>>,
    pub(super) requests: &'a RequestTasks,
    pub(super) notifications: &'a NotificationTransactions,
    /// Cleared once the notifications are closed.
    pub(super) notifications_open: &'a mut bool,
    pub(super) idle_reap: &'a mut IdleReap,
    pub(super) receivers: &'a mut SegmentedRequests,
    pub(super) turns: &'a mut HeldTurns,
    pub(super) apdus: &'a mut A,
}

/// How a wait with a transfer open ended.
pub(super) enum Waited {
    /// A frame to dispatch. What was due before it has ended.
    Frame(ReceivedApdu),
    /// Nothing to dispatch: the loop makes its next turn.
    Again,
    /// Ingress has closed, and the queue is empty.
    Closed,
}

impl<T: TransportPort + 'static, A: Apdus> WhileOpen<'_, T, A> {
    /// End what is due and wait for the next frame, by the rule in
    /// [`held_turns`]. The table gives up every due transfer, and its saved
    /// segments, before the first Abort awaits.
    pub(super) async fn next(mut self) -> Waited {
        let now = held_turns::now();
        self.turns.end(self.apdus.queued(), now);
        let expired = self
            .receivers
            .expire(self.turns.next_began().unwrap_or(now));
        if !expired.is_empty() {
            // The Aborts make a turn of their own.
            self.turns.begin(now);
            BACnetServer::abort_expired(self.network, expired).await;
            self.turns.end(self.apdus.queued(), held_turns::now());
            if self.receivers.is_empty() {
                return Waited::Again;
            }
        }

        let (received, taken) = if self.turns.next_began().is_some() {
            match self.next_counted().await {
                Some(counted) => counted,
                None => {
                    self.turns.none_waiting();
                    return Waited::Again;
                }
            }
        } else {
            tokio::select! {
                () = wait_receive_deadline(self.receivers) => return Waited::Again,
                result = self.notifications.join_next(), if *self.notifications_open => {
                    *self.notifications_open = result.is_some();
                    NotificationTransactions::observe(result);
                    return Waited::Again;
                }
                () = self.idle_reap.tick(), if !self.requests.is_empty() => return Waited::Again,
                received = self.apdus.recv() => match received {
                    Some(received) => (received, 1),
                    None => return Waited::Closed,
                },
            }
        };

        // Input and the timer can become ready together. Apply expiry before
        // interpreting this frame in either scheduling order.
        let expired = self.due_before(&received, taken);
        if !expired.is_empty() {
            BACnetServer::abort_expired(self.network, expired).await;
        }
        Waited::Frame(received)
    }

    /// The next counted frame, and how many of the queue it took, or `None`
    /// when the queue has none left, without waiting for one. Every
    /// notification that has finished is joined first.
    ///
    /// Cancel safe: this waits only before it takes a frame, when the task has
    /// used up its turn on the runtime.
    async fn next_counted(&mut self) -> Option<(ReceivedApdu, usize)> {
        loop {
            tokio::select! {
                biased;
                result = self.notifications.join_next(), if *self.notifications_open => {
                    *self.notifications_open = result.is_some();
                    NotificationTransactions::observe(result);
                }
                () = tokio::task::consume_budget() => return self.apdus.try_recv(),
            }
        }
    }

    /// The turn of `received`, the last of the `taken` frames that left the
    /// queue, begins: take out what is due by the time that goes for it. The
    /// transfer that a first segment replaces ends without an Abort.
    fn due_before(&mut self, received: &ReceivedApdu, taken: usize) -> Vec<Opening> {
        let now = held_turns::now();
        self.turns.begin(now);
        let at = self.turns.take(taken).unwrap_or(now);
        // By the time now, not `at`, by which the old transfer could still be
        // open, and the new request would be joined to it.
        if let Some(invoke_id) = first_segment(received) {
            self.receivers.forget_due(
                &received.source_mac,
                received.source_network.as_ref(),
                invoke_id,
                received.provenance.clone(),
                now,
            );
        }
        self.receivers.expire(at)
    }
}

/// The invoke ID of a first segment addressed to this device.
fn first_segment(received: &ReceivedApdu) -> Option<u8> {
    match apdu::decode_apdu(received.apdu.clone()) {
        Ok(Apdu::ConfirmedRequest(request))
            if request.segmented
                && !received.is_group
                && request.sequence_number.unwrap_or(0) == 0 =>
        {
            Some(request.invoke_id)
        }
        _ => None,
    }
}

/// A requester's Abort (server bit clear) ends the transfer it names
/// (Clause 5.4.5.2). A side effect only: the Abort still goes on to
/// `dispatch`, which ends the segmented answers it names.
pub(super) fn remove_peer_aborted_request(
    receivers: &mut SegmentedRequests,
    received: &ReceivedApdu,
    decoded: &Apdu,
) {
    if let Apdu::Abort(abort) = decoded
        && !abort.sent_by_server
    {
        receivers.abort(
            &received.source_mac,
            received.source_network.as_ref(),
            abort.invoke_id,
            received.provenance.clone(),
        );
    }
}
