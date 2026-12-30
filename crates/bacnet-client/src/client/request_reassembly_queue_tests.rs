//! The reassembly task's queue under load (#3257): what finds it full draws
//! nothing, so no request is reported failed and then delivered; and before
//! the task takes a segment, it ends the transfers that were due when the
//! segment came, however long a send held the task.
use super::*;
use bacnet_endpoint_core::segmented_request::PROGRESS_TIMEOUT;
use bacnet_network::response_route::ResponseRoute;

/// An Abort that names no transfer, to take a place in the queue.
fn filler() -> Apdu {
    Apdu::Abort(AbortPdu {
        sent_by_server: false,
        invoke_id: 30,
        abort_reason: AbortReason::OTHER,
    })
}

/// A two-segment COV notification for `process`, whose first segment the
/// task has taken: it is held sending that segment's Segment-ACK, so
/// nothing leaves the queue until the test releases the send.
async fn held_after_the_first_segment(lab: &mut Lab, process: u32) -> Vec<Apdu> {
    let handle = lab.client.transport().handle();
    let data = cov_body(process);
    let parts = segments(30, COV, &data, data.len().div_ceil(2), 1);
    assert_eq!(parts.len(), 2);
    handle.block_next_send();
    lab.from(&PEER, &parts[0]).await;
    handle.wait_blocked().await;
    segment_ack(lab.next(&PEER).await, 30, 0, false, 1);
    parts
}

/// The last segment waits in a full queue when its repeat comes. The repeat
/// draws no Abort, and the request is delivered once.
#[tokio::test(start_paused = true)]
async fn full_handoff_drops_repeated_final_segment_without_terminating_the_queued_request() {
    let mut lab = lab(true).await;
    let handle = lab.client.transport().handle();
    let mut events = lab.client.cov_notifications();
    let parts = held_after_the_first_segment(&mut lab, 62).await;

    lab.from(&PEER, &parts[1]).await;
    for _ in 1..QUEUE {
        lab.from(&OTHER, &filler()).await;
    }
    lab.dispatch_fence().await;
    assert_eq!(lab.full_drops(), 0, "the queue is full, and took them all");
    // The repeat, and another peer's Abort.
    lab.from(&PEER, &parts[1]).await;
    lab.from(&OTHER, &filler()).await;
    lab.dispatch_fence().await;
    assert_eq!(lab.full_drops(), 2);

    handle.release_sends(1);
    segment_ack(lab.next(&PEER).await, 30, 1, false, 1);
    simple_ack(lab.next(&PEER).await, 30, COV);
    let event = events.try_recv().unwrap();
    assert_eq!(event.subscriber_process_identifier(), 62);
    lab.quiet().await;
    assert!(events.try_recv().is_err(), "delivered once");
    lab.client.stop().await.unwrap();
}

/// A segment that is no repeat finds the queue full: it is counted and
/// unanswered, its transfer stays open, and the segment sent again after
/// the peer's segment timeout completes it.
#[tokio::test(start_paused = true)]
async fn a_segment_dropped_by_a_full_queue_completes_its_transfer_when_sent_again() {
    let mut lab = lab(true).await;
    let handle = lab.client.transport().handle();
    let mut events = lab.client.cov_notifications();
    let parts = held_after_the_first_segment(&mut lab, 63).await;

    for _ in 0..QUEUE {
        lab.from(&OTHER, &filler()).await;
    }
    lab.from(&PEER, &parts[1]).await;
    lab.dispatch_fence().await;
    assert_eq!(lab.full_drops(), 1, "only the segment");
    let warning = {
        let tsm = lab.client.tsm.lock();
        Arc::clone(&tsm.request_reassembly.as_ref().unwrap().full_warning)
    };
    assert_eq!(warning.note(), None, "it was logged as a warning just now");

    handle.release_sends(1);
    lab.quiet().await;
    assert!(events.try_recv().is_err());
    assert_eq!(lab.transfers().map(|(open, _)| open), Some(1));

    tokio::time::sleep(Duration::from_millis(TSEG_MS)).await;
    lab.from(&PEER, &parts[1]).await;
    segment_ack(lab.next(&PEER).await, 30, 1, false, 1);
    simple_ack(lab.next(&PEER).await, 30, COV);
    let event = events.recv().await.unwrap();
    assert_eq!(event.subscriber_process_identifier(), 63);
    lab.quiet().await;
    assert!(events.try_recv().is_err(), "delivered once");
    assert_eq!(lab.full_drops(), 1);
    lab.client.stop().await.unwrap();
}

/// A reassembly task over `table`, with `queued` from [`OTHER`] waiting for
/// it, on `lab`'s link and channels.
fn reassembling(
    lab: &Lab,
    table: SegmentedRequests,
    queued: Vec<ConfirmedRequestPdu>,
) -> (mpsc::Sender<Handed>, tokio::task::JoinHandle<()>) {
    let (queue, receiver) = mpsc::channel(QUEUE);
    for request in queued {
        let handed = Handed::Segment {
            source_mac: MacAddr::from_slice(&OTHER),
            source_network: None,
            reply: InboundReply::new(ResponseRoute::unverified(), None),
            request,
            arrived: now(),
        };
        assert!(queue.try_send(handed).is_ok());
    }
    let worker = tokio::spawn(BACnetClient::reassemble(
        Arc::downgrade(&lab.client.network),
        receiver,
        Arc::new(SyncMutex::new(table)),
        Outlets {
            paths: Arc::clone(&lab.client.routed_path_limits),
            cov_tx: lab.client.cov_tx.clone(),
            event_tx: lab.client.event_tx.clone(),
            policy: cov_notifications::default_confirmed_cov_notification_ack_policy(),
            decode_warning: WarnThrottle::default(),
            response_warning: WarnThrottle::default(),
        },
    ));
    (queue, worker)
}

/// One peer's transfer is due and sixteen of another's segments wait in the
/// queue before the task first runs: they came after it was due, so it ends
/// first. Then they are all taken.
#[tokio::test(start_paused = true)]
async fn a_due_transfer_expires_before_a_busy_peers_queued_segments() {
    let mut lab = lab(true).await;
    let whole = cov_body(7);
    let Apdu::ConfirmedRequest(first) = segment(1, COV, 0, 1, true, whole.slice(..4)) else {
        unreachable!()
    };
    // A segment timeout so long that only the progress clock is due.
    let mut table = SegmentedRequests::new(Duration::from_secs(30));
    let opening = Segment {
        source_mac: &PEER,
        source_network: None,
        route: &ResponseRoute::unverified(),
        request: &first,
    };
    assert!(matches!(table.receive(opening, now()), Receipt::Ack(_)));
    tokio::time::advance(PROGRESS_TIMEOUT).await;

    let queued = (0..16).map(|invoke_id| ConfirmedRequestPdu {
        invoke_id,
        ..first.clone()
    });
    let (queue, worker) = reassembling(&lab, table, queued.collect());
    // Both are ready the first time the task is polled.
    aborted(lab.next(&PEER).await, 1, AbortReason::OTHER);
    for invoke_id in 0..16 {
        segment_ack(lab.next(&OTHER).await, invoke_id, 0, false, 1);
    }
    drop(queue);
    timeout(WAIT, worker).await.unwrap().unwrap();
    lab.client.stop().await.unwrap();
}

/// A requester's Abort waits in the queue for a transfer that is due: the
/// transfer ends, and the requester hears nothing of it. An Abort for the
/// invoke ID could end the next request it sends under that ID.
#[tokio::test(start_paused = true)]
async fn a_requesters_abort_that_waited_ends_its_due_transfer_without_a_word() {
    let mut lab = lab(true).await;
    let Apdu::ConfirmedRequest(first) = segment(1, COV, 0, 1, true, cov_body(7).slice(..4)) else {
        unreachable!()
    };
    let mut table = SegmentedRequests::new(Duration::from_secs(30));
    let opening = Segment {
        source_mac: &PEER,
        source_network: None,
        route: &ResponseRoute::unverified(),
        request: &first,
    };
    assert!(matches!(table.receive(opening, now()), Receipt::Ack(_)));
    tokio::time::advance(PROGRESS_TIMEOUT).await;

    let (queue, worker) = reassembling(&lab, table, Vec::new());
    let abort = Handed::Abort {
        source_mac: MacAddr::from_slice(&PEER),
        source_network: None,
        invoke_id: 1,
        provenance: TransportProvenance::unverified(),
    };
    // Both are ready the first time the task is polled.
    assert!(queue.try_send(abort).is_ok());
    drop(queue);
    timeout(WAIT, worker).await.unwrap().unwrap();
    lab.dispatch_fence().await;
    lab.client.stop().await.unwrap();
}

/// Open a transfer from [`PEER`] under each of `invoke_ids`, a COV
/// notification in `count` segments for the process of the same number, and
/// return the segments after the first.
async fn opened(lab: &mut Lab, invoke_ids: std::ops::Range<u8>, count: usize) -> Vec<Vec<Apdu>> {
    let mut rest = Vec::new();
    for invoke_id in invoke_ids {
        let data = cov_body(invoke_id.into());
        let mut parts = segments(invoke_id, COV, &data, data.len().div_ceil(count), 1);
        assert_eq!(parts.len(), count);
        let first = parts.remove(0);
        lab.from(&PEER, &first).await;
        segment_ack(lab.next(&PEER).await, invoke_id, 0, false, 1);
        rest.push(parts);
    }
    rest
}

/// Hold the task in a send to [`OTHER`], as a link does that looks up its
/// address: the acknowledgement of a request in one segment, which leaves
/// no transfer.
async fn held_in_a_send_to_another_peer(lab: &mut Lab) {
    let handle = lab.client.transport().handle();
    let read = ConfirmedServiceChoice::READ_PROPERTY;
    let whole = segment(40, read, 0, 1, false, Bytes::from_static(&[0x0c]));
    handle.block_next_send();
    lab.from(&OTHER, &whole).await;
    handle.wait_blocked().await;
    segment_ack(lab.next(&OTHER).await, 40, 0, false, 1);
}

/// Let that send go, and take the Reject that follows it.
async fn released(lab: &mut Lab) {
    lab.client.transport().handle().release_sends(1);
    let Apdu::Reject(reject) = lab.next(&OTHER).await else {
        panic!("the held request is answered first");
    };
    assert_eq!(reject.invoke_id, 40);
}

/// A peer's next segment comes `millis` later, while the task is held, and
/// has been handed over when this returns.
async fn comes_after(lab: &mut Lab, millis: u64, segment: &Apdu) {
    tokio::time::sleep(Duration::from_millis(millis)).await;
    lab.from(&PEER, segment).await;
    lab.dispatch_fence().await;
}

/// The last segment of a notification comes in time, and the task, held in
/// a send to another peer, takes it once four segment timeouts are over: the
/// notification is delivered.
#[tokio::test(start_paused = true)]
async fn a_segment_that_came_in_time_counts_however_long_the_task_was_held() {
    let mut lab = lab(true).await;
    let mut events = lab.client.cov_notifications();
    let rest = opened(&mut lab, 1..2, 2).await;
    held_in_a_send_to_another_peer(&mut lab).await;
    comes_after(&mut lab, 4 * TSEG_MS - 100, &rest[0][0]).await;
    tokio::time::sleep(Duration::from_millis(10 * TSEG_MS)).await;
    released(&mut lab).await;

    segment_ack(lab.next(&PEER).await, 1, 1, false, 1);
    simple_ack(lab.next(&PEER).await, 1, COV);
    let event = events.try_recv().unwrap();
    assert_eq!(event.subscriber_process_identifier(), 1);
    lab.quiet().await;
    assert_eq!(lab.transfers(), Some((0, 0)));
    lab.client.stop().await.unwrap();
}

/// The same segment comes after four segment timeouts, still while the task
/// is held: its transfer had ended by then.
#[tokio::test(start_paused = true)]
async fn a_segment_that_came_late_finds_its_transfer_ended_after_a_hold() {
    let mut lab = lab(true).await;
    let mut events = lab.client.cov_notifications();
    let rest = opened(&mut lab, 1..2, 2).await;
    held_in_a_send_to_another_peer(&mut lab).await;
    comes_after(&mut lab, 4 * TSEG_MS + 100, &rest[0][0]).await;
    released(&mut lab).await;

    aborted(
        lab.next(&PEER).await,
        1,
        AbortReason::INVALID_APDU_IN_THIS_STATE,
    );
    lab.quiet().await;
    assert!(events.try_recv().is_err(), "nothing is delivered");
    assert_eq!(lab.transfers(), Some((0, 0)));
    lab.client.stop().await.unwrap();
}

/// Four transfers are open when the task is held past all their deadlines.
/// Each is judged by when its own segment came: two in time, one late, and
/// one not at all.
#[tokio::test(start_paused = true)]
async fn each_transfer_a_hold_ran_past_is_judged_by_when_its_segment_came() {
    let mut lab = lab(true).await;
    let mut events = lab.client.cov_notifications();
    let rest = opened(&mut lab, 1..5, 2).await;
    held_in_a_send_to_another_peer(&mut lab).await;
    comes_after(&mut lab, TSEG_MS, &rest[0][0]).await;
    comes_after(&mut lab, 2 * TSEG_MS, &rest[1][0]).await;
    comes_after(&mut lab, 2 * TSEG_MS, &rest[2][0]).await;
    tokio::time::sleep(Duration::from_millis(TSEG_MS)).await;
    released(&mut lab).await;

    for invoke_id in [1, 2] {
        segment_ack(lab.next(&PEER).await, invoke_id, 1, false, 1);
        simple_ack(lab.next(&PEER).await, invoke_id, COV);
        let event = events.try_recv().unwrap();
        assert_eq!(event.subscriber_process_identifier(), invoke_id.into());
    }
    aborted(
        lab.next(&PEER).await,
        3,
        AbortReason::INVALID_APDU_IN_THIS_STATE,
    );
    lab.quiet().await;
    assert!(events.try_recv().is_err(), "two are delivered");
    assert_eq!(lab.transfers(), Some((0, 0)), "the fourth ended too");
    lab.client.stop().await.unwrap();
}

/// A segment that waited out four segment timeouts restarts its transfer's
/// clock when the task takes it: its peer hears of it only then, and the
/// next segment, a second later, completes the notification.
#[tokio::test(start_paused = true)]
async fn a_transfers_clock_restarts_when_its_waiting_segment_is_taken() {
    let mut lab = lab(true).await;
    let mut events = lab.client.cov_notifications();
    let rest = opened(&mut lab, 1..2, 3).await;
    held_in_a_send_to_another_peer(&mut lab).await;
    comes_after(&mut lab, TSEG_MS, &rest[0][0]).await;
    tokio::time::sleep(Duration::from_millis(5 * TSEG_MS)).await;
    released(&mut lab).await;
    segment_ack(lab.next(&PEER).await, 1, 1, false, 1);

    tokio::time::sleep(Duration::from_millis(TSEG_MS)).await;
    lab.from(&PEER, &rest[0][1]).await;
    segment_ack(lab.next(&PEER).await, 1, 2, false, 1);
    simple_ack(lab.next(&PEER).await, 1, COV);
    let event = events.try_recv().unwrap();
    assert_eq!(event.subscriber_process_identifier(), 1);
    lab.quiet().await;
    lab.client.stop().await.unwrap();
}

/// The link holds the Segment-ACK of a notification's first segment for
/// longer than four segment timeouts, and the next segment comes 10 ms after
/// it left: the notification is delivered (#3277).
#[tokio::test(start_paused = true)]
async fn a_transfers_clocks_start_once_its_acknowledgement_is_sent() {
    let mut lab = lab(true).await;
    let mut events = lab.client.cov_notifications();
    let parts = held_after_the_first_segment(&mut lab, 64).await;
    tokio::time::sleep(Duration::from_millis(4 * TSEG_MS + 100)).await;
    lab.client.transport().handle().release_sends(1);
    tokio::time::sleep(Duration::from_millis(10)).await;
    lab.from(&PEER, &parts[1]).await;

    segment_ack(lab.next(&PEER).await, 30, 1, false, 1);
    simple_ack(lab.next(&PEER).await, 30, COV);
    let event = events.try_recv().unwrap();
    assert_eq!(event.subscriber_process_identifier(), 64);
    lab.quiet().await;
    assert!(events.try_recv().is_err(), "delivered once");
    lab.client.stop().await.unwrap();
}

/// A notifier gives up without an Abort and starts another notification
/// under the same invoke ID while the task is held for longer than 16 s. The
/// new one hears nothing of the old one, and only it is delivered (#3277).
#[tokio::test(start_paused = true)]
async fn a_new_request_under_the_same_invoke_id_draws_no_abort_for_the_old_one() {
    // Four segment timeouts are 20 s: the 16 s without progress come first,
    // and they end a transfer with an Abort.
    // The new one comes after that, or before it and is taken after it.
    for (comes, held_on) in [(17_000, 0), (15_000, 2_000)] {
        let mut lab = lab_timed(true, None, 5_000).await;
        let mut events = lab.client.cov_notifications();
        let _given_up = opened(&mut lab, 1..2, 2).await;
        held_in_a_send_to_another_peer(&mut lab).await;
        let data = cov_body(65);
        let new = segments(1, COV, &data, data.len().div_ceil(2), 1);
        comes_after(&mut lab, comes, &new[0]).await;
        tokio::time::sleep(Duration::from_millis(held_on)).await;
        released(&mut lab).await;

        segment_ack(lab.next(&PEER).await, 1, 0, false, 1);
        lab.from(&PEER, &new[1]).await;
        segment_ack(lab.next(&PEER).await, 1, 1, false, 1);
        simple_ack(lab.next(&PEER).await, 1, COV);
        let event = events.try_recv().unwrap();
        assert_eq!(event.subscriber_process_identifier(), 65);
        lab.quiet().await;
        assert!(events.try_recv().is_err(), "only the new one is delivered");
        lab.client.stop().await.unwrap();
    }
}

/// The old transfer falls due only after its new first segment has left the
/// queue, while the link holds the Abort for another peer's transfer: the new
/// request gets a transfer of its own all the same.
#[tokio::test(start_paused = true)]
async fn a_new_request_behind_another_transfers_held_abort_opens_its_own() {
    let mut lab = lab_timed(true, None, 5_000).await;
    let handle = lab.client.transport().handle();
    let first = |invoke_id: u8| segment(invoke_id, COV, 0, 1, true, cov_body(68).slice(..4));
    // OTHER's falls due at 16 s, PEER's at 18 s.
    lab.from(&OTHER, &first(2)).await;
    segment_ack(lab.next(&OTHER).await, 2, 0, false, 1);
    tokio::time::sleep(Duration::from_secs(2)).await;
    lab.from(&PEER, &first(1)).await;
    segment_ack(lab.next(&PEER).await, 1, 0, false, 1);
    held_in_a_send_to_another_peer(&mut lab).await;
    comes_after(&mut lab, 15_000, &first(1)).await;
    // The Reject for the held request, then OTHER's Abort.
    handle.block_next_send();
    released(&mut lab).await;
    handle.block_next_send();
    handle.release_sends(1);
    handle.wait_blocked().await;
    aborted(lab.next(&OTHER).await, 2, AbortReason::OTHER);
    tokio::time::sleep(Duration::from_secs(5)).await;
    handle.release_sends(1);

    segment_ack(lab.next(&PEER).await, 1, 0, false, 1);
    lab.client.stop().await.unwrap();
}

/// The peer's 16 transfers, all it may have, fall due while its new request
/// waits in the queue: one of them ends for it, and the request isn't refused.
#[tokio::test(start_paused = true)]
async fn a_due_transfer_ends_before_the_peers_share_refuses_a_request() {
    let mut lab = lab_timed(true, None, 5_000).await;
    let first = |invoke_id| segment(invoke_id, COV, 0, 1, true, cov_body(69).slice(..4));
    for invoke_id in 1..=16 {
        lab.from(&PEER, &first(invoke_id)).await;
        segment_ack(lab.next(&PEER).await, invoke_id, 0, false, 1);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    held_in_a_send_to_another_peer(&mut lab).await;
    comes_after(&mut lab, 1_000, &first(17)).await;
    tokio::time::sleep(Duration::from_secs(17)).await;
    released(&mut lab).await;

    aborted(lab.next(&PEER).await, 1, AbortReason::OTHER);
    segment_ack(lab.next(&PEER).await, 17, 0, false, 1);
    lab.client.stop().await.unwrap();
}

/// Eight peers have 127 of the 128 places, and [`PEER`] the one that is due
/// for the longest. The eighth asks for one more ahead of PEER's last segment,
/// which came in time: it pays with a transfer of its own, and PEER's
/// notification is delivered (#3277).
#[tokio::test(start_paused = true)]
async fn a_peer_in_a_full_table_pays_with_its_own_due_transfer() {
    let mut lab = lab_timed(true, None, 5_000).await;
    let mut events = lab.client.cov_notifications();
    let rest = opened(&mut lab, 1..2, 2).await;
    let first = |invoke_id| segment(invoke_id, COV, 0, 1, true, cov_body(70).slice(..4));
    let handle = lab.client.transport().handle();
    for place in 0..127 {
        tokio::time::sleep(Duration::from_millis(1)).await;
        if place == 126 {
            // The task is held in the last one's Segment-ACK.
            handle.block_next_send();
        }
        let (peer, invoke_id) = ([0x10 + place / 16], 1 + place % 16);
        lab.from(&peer, &first(invoke_id)).await;
        segment_ack(lab.next(&peer).await, invoke_id, 0, false, 1);
    }
    handle.wait_blocked().await;
    lab.from(&[0x17], &first(16)).await;
    comes_after(&mut lab, 1_000, &rest[0][0]).await;
    tokio::time::sleep(Duration::from_secs(17)).await;
    handle.release_sends(1);

    aborted(lab.next(&[0x17]).await, 1, AbortReason::OTHER);
    segment_ack(lab.next(&[0x17]).await, 16, 0, false, 1);
    segment_ack(lab.next(&PEER).await, 1, 1, false, 1);
    simple_ack(lab.next(&PEER).await, 1, COV);
    let event = events.try_recv().unwrap();
    assert_eq!(event.subscriber_process_identifier(), 1);
    lab.client.stop().await.unwrap();
}

/// The first segment comes again while the task is held in a send to another
/// peer, and its transfer isn't due yet when the task takes it: the segments
/// saved stay, and the repeat draws nothing, as with no hold (#3277).
#[tokio::test(start_paused = true)]
async fn a_first_segment_repeated_in_a_live_transfer_keeps_what_is_saved() {
    let mut lab = lab(true).await;
    let mut events = lab.client.cov_notifications();
    let data = cov_body(66);
    let parts = segments(1, COV, &data, data.len().div_ceil(4), 3);
    assert_eq!(parts.len(), 4);
    lab.from(&PEER, &parts[0]).await;
    segment_ack(lab.next(&PEER).await, 1, 0, false, 3);
    lab.from(&PEER, &parts[1]).await;
    lab.from(&PEER, &parts[2]).await;
    held_in_a_send_to_another_peer(&mut lab).await;
    comes_after(&mut lab, TSEG_MS, &parts[0]).await;
    tokio::time::sleep(Duration::from_millis(2 * TSEG_MS)).await;
    released(&mut lab).await;
    lab.quiet().await;

    lab.from(&PEER, &parts[3]).await;
    segment_ack(lab.next(&PEER).await, 1, 3, false, 3);
    simple_ack(lab.next(&PEER).await, 1, COV);
    let event = events.try_recv().unwrap();
    assert_eq!(event.subscriber_process_identifier(), 66);
    lab.quiet().await;
    lab.client.stop().await.unwrap();
}

/// A notifier that only repeats its first segment is ended after the 16 s
/// without progress and the time its own Segment-ACKs were held (#3277).
#[tokio::test(start_paused = true)]
async fn a_peer_that_repeats_itself_is_ended_after_sixteen_seconds_and_the_holds() {
    for holds in [[0, 0], [3, 4]] {
        let mut lab = lab_timed(true, None, 5_000).await;
        let handle = lab.client.transport().handle();
        let first = segment(1, COV, 0, 1, true, cov_body(67).slice(..4));
        let start = tokio::time::Instant::now();
        lab.from(&PEER, &first).await;
        segment_ack(lab.next(&PEER).await, 1, 0, false, 1);
        for held in holds {
            tokio::time::sleep(Duration::from_secs(5)).await;
            handle.block_next_send();
            lab.from(&PEER, &first).await;
            handle.wait_blocked().await;
            segment_ack(lab.next(&PEER).await, 1, 0, true, 1);
            tokio::time::sleep(Duration::from_secs(held)).await;
            handle.release_sends(1);
        }
        let limit = start + Duration::from_secs(16 + holds[0] + holds[1]);
        tokio::time::sleep_until(limit - Duration::from_millis(1)).await;
        assert_eq!(lab.transfers().map(|(open, _)| open), Some(1));
        tokio::time::sleep(Duration::from_millis(2)).await;
        assert_eq!(lab.transfers().map(|(open, _)| open), Some(0));
        aborted(lab.next(&PEER).await, 1, AbortReason::OTHER);
        lab.client.stop().await.unwrap();
    }
}
