//! The reassembly task's queue under load (#3257): what finds it full draws
//! nothing, so no request is reported failed and then delivered, and a
//! transfer that is due ends before the segments the queue holds.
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

/// One peer's transfer is due and another's segments fill the queue before
/// the task first runs: the due one ends first. Then the queue is taken
/// whole, so the timer doesn't hold it back.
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
