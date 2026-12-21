//! The segment timer's expiry, called on its own (#2558). The wait reaches
//! it only when the timer and a segment's progress are ready in the same
//! poll and the select takes the timer, a race no end-to-end test can pin:
//! here the transaction's state is set by hand first. A retry that its
//! stopped link refuses (#1833). And where the wait's timers come from: the
//! client's configuration, read without the TSM lock (#2896).

use super::*;
use bacnet_transport::test_transport::{SentFrame, StartMode, TestTransport};
use bacnet_types::enums::{AbortReason, ObjectType, PropertyIdentifier};
use bacnet_types::error::Lifecycle;
use bacnet_types::primitives::ObjectIdentifier;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

const PEER: &[u8] = &[0x02];

fn is_tsm_timeout<T>(ended: &Result<T, Error>) -> bool {
    matches!(
        ended,
        Err(Error::Remote(RemoteError::Abort { reason })) if *reason == AbortReason::TSM_TIMEOUT
    )
}

/// The wait times each attempt by the client's APDU timeout and sends the
/// request again as often as its retries allow (#2896). With 250 ms and two
/// retries the request goes out three times, 250 ms apart, and ends 250 ms
/// after the last; the defaults would wait 6 s and retry three times.
#[tokio::test(start_paused = true)]
async fn the_wait_times_its_attempts_by_the_client_s_configuration() {
    const TIMEOUT: Duration = Duration::from_millis(250);
    let (sends_tx, mut sends) = mpsc::unbounded_channel::<(tokio::time::Instant, SentFrame)>();
    let transport = TestTransport::builder()
        .local_mac(&[0x01])
        .start(StartMode::Fresh(4))
        .on_send(move |frame| {
            let _ = sends_tx.send((tokio::time::Instant::now(), frame));
            std::future::ready(Ok(()))
        })
        .build();
    let config = ClientConfig {
        requests: RequestSettings::new()
            .with_apdu_timeout(Duration::from_millis(250))
            .with_apdu_retries(2),
        ..ClientConfig::default()
    };
    let client = BACnetClient::start(config, transport).await.unwrap();
    let object = ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 1).unwrap();
    let ended = client
        .read_property(PEER, object, PropertyIdentifier::PRESENT_VALUE, None)
        .await;
    let ended_at = tokio::time::Instant::now();
    assert!(is_tsm_timeout(&ended), "{ended:?}");

    let mut attempts = Vec::new();
    while let Ok((at, frame)) = sends.try_recv() {
        if frame.broadcast {
            continue;
        }
        assert_eq!(frame.mac.as_slice(), PEER);
        let Apdu::ConfirmedRequest(request) = frame.apdu() else {
            panic!("expected the request, got {:?}", frame.apdu());
        };
        attempts.push((at, request.invoke_id));
    }
    assert_eq!(attempts.len(), 3, "the request and its two retries");
    assert!(attempts.iter().all(|&(_, id)| id == attempts[0].1));
    let mut ends: Vec<_> = attempts.iter().map(|&(at, _)| at).collect();
    ends.push(ended_at);
    for pair in ends.windows(2) {
        let waited = pair[1] - pair[0];
        assert!(
            (TIMEOUT..TIMEOUT + Duration::from_millis(5)).contains(&waited),
            "an attempt waited {waited:?}, expected {TIMEOUT:?}"
        );
    }
}

/// The wait takes no TSM lock to begin (#2896). The request's send is held;
/// another thread takes the TSM lock; the send is let go and the request
/// polled once on this thread, so nothing else here runs meanwhile. The
/// request gets into its wait with the lock still held. A wait that took the
/// lock would block this thread until the holder gave up, and fail the test.
///
/// The one poll must run from the released send to the wait's `select!`.
/// That holds while the send path has no await that yields after the
/// transport's send gate. If one is added there (a pacer, an async lock),
/// the poll stops early and this test passes without reaching the wait:
/// check it again with the wait taking the lock, which must fail it.
#[tokio::test(start_paused = true)]
async fn the_wait_begins_while_another_thread_holds_the_tsm_lock() {
    let transport = TestTransport::builder()
        .local_mac(&[0x01])
        .start(StartMode::Fresh(4))
        .build();
    let handle = transport.handle();
    let config = ClientConfig {
        requests: RequestSettings::new()
            .with_apdu_timeout(Duration::from_secs(1))
            .with_apdu_retries(0),
        ..ClientConfig::default()
    };
    let client = BACnetClient::start(config, transport).await.unwrap();
    let object = ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 1).unwrap();
    handle.block_next_send();
    let mut read =
        std::pin::pin!(client.read_property(PEER, object, PropertyIdentifier::PRESENT_VALUE, None));
    tokio::select! {
        biased;
        () = handle.wait_blocked() => {}
        ended = &mut read => panic!("the request ended before its send was held: {ended:?}"),
    }

    let tsm = Arc::clone(&client.tsm);
    let (locked_tx, locked) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let _held = tsm.lock();
        locked_tx.send(()).unwrap();
        // Let go by the test once the request is in its wait; giving up
        // instead is what unblocks a wait that took the lock.
        release_rx.recv_timeout(Duration::from_secs(10)).is_ok()
    });
    locked.recv().unwrap();
    handle.release_sends(1);
    let polled = std::future::poll_fn(|cx| Poll::Ready(read.as_mut().poll(cx))).await;
    let _ = release.send(());
    assert!(
        holder.join().unwrap(),
        "the wait blocked on the TSM lock another thread held"
    );
    assert!(polled.is_pending(), "the request ended instead of waiting");

    let ended = read.await;
    assert!(is_tsm_timeout(&ended), "{ended:?}");
}

/// A request that went out, whose link then stopped while the client ran
/// on (#1833): the link refuses its retry for its state, and the request
/// ends cut off as one that went out, which the device may have carried
/// out, not with that refusal, which says nothing was done. A request
/// after the stop gets the refusal itself: nothing of it left. The test
/// holds the link's receive queue open, so the client's receive side runs
/// on: one that ended would end both requests at once (#3160).
#[tokio::test(start_paused = true)]
async fn a_retry_its_stopped_link_refuses_ends_the_request_cut_off_as_sent() {
    let (_inbound, inbound_rx) = tokio::sync::mpsc::channel(4);
    let transport = TestTransport::builder()
        .local_mac(&[0x01])
        .inbound(inbound_rx)
        .build();
    let sent = transport.handle().sent();
    let config = ClientConfig {
        requests: RequestSettings::new()
            .with_apdu_timeout(Duration::from_secs(1))
            .with_apdu_retries(1),
        ..ClientConfig::default()
    };
    let client = Arc::new(BACnetClient::start(config, transport).await.unwrap());
    let object = ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 1).unwrap();
    let present = PropertyIdentifier::PRESENT_VALUE;
    let read = tokio::spawn({
        let client = Arc::clone(&client);
        async move { client.read_property(PEER, object, present, None).await }
    });
    while sent.is_empty() {
        tokio::task::yield_now().await;
    }
    client.transport().stop().await.unwrap();
    tokio::time::advance(Duration::from_millis(1_100)).await;
    let ended = read.await.unwrap();
    assert!(
        matches!(ended, Err(Error::RequestCutOff { sent: true })),
        "{ended:?}"
    );
    assert_eq!(sent.len(), 1, "the retry went nowhere");
    let refused = client.read_property(PEER, object, present, None).await;
    assert!(
        matches!(refused, Err(Error::State(Lifecycle::NotRunning, _))),
        "{refused:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_segment_timer_expiry_follows_the_transaction_s_phase_and_generation() {
    let transport = TestTransport::builder()
        .local_mac(&[0x01])
        .start(StartMode::Fresh(4))
        .build();
    let client = BACnetClient::start(ClientConfig::default(), transport)
        .await
        .unwrap();
    let (invoke_id, registration) = client
        .tsm
        .lock()
        .register_coordinated_transaction_with_progress(
            MacAddr::from_slice(PEER),
            CanonicalPeer::direct(PEER),
            ConfirmedServiceChoice::READ_PROPERTY,
            false,
        )
        .unwrap();
    let mut response_rx = registration.response;
    let owner = registration.owner;
    let tsm_mac = MacAddr::from_slice(PEER);
    let wait_for = ConfirmedWait {
        target: ConfirmedTarget::Local { mac: PEER },
        tsm_mac: &tsm_mac,
        invoke_id,
        owner: &owner,
        retry_apdu: None,
    };

    // The timer ran out for the first segment, and another came since: the
    // wait goes on, timed from the later one.
    let first = client
        .tsm
        .lock()
        .begin_segmented_response(PEER, invoke_id, &owner)
        .unwrap();
    let later = client
        .tsm
        .lock()
        .record_segmented_response_activity(PEER, invoke_id, &owner)
        .unwrap();
    assert_ne!(first, later);
    match client
        .segment_timer_expired(&wait_for, first, &mut response_rx)
        .await
    {
        Expired::Wait(TransactionProgress::SegmentedResponse { generation }) => {
            assert_eq!(generation, later);
        }
        Expired::Wait(TransactionProgress::AwaitingResponse) => {
            panic!("activity since the timer was set went back to AWAIT_CONFIRMATION")
        }
        Expired::End(result) => {
            panic!("activity since the timer was set ended the wait: {result:?}")
        }
    }

    // Back in AWAIT_CONFIRMATION, the wait goes on there.
    assert!(
        client
            .tsm
            .lock()
            .reset_segmented_response(PEER, invoke_id, &owner)
    );
    assert!(matches!(
        client
            .segment_timer_expired(&wait_for, later, &mut response_rx)
            .await,
        Expired::Wait(TransactionProgress::AwaitingResponse)
    ));
    // Neither expiry ended the transaction.
    assert_eq!(client.tsm.lock().pending_count(), 1);
}
