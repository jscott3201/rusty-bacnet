//! What a routed path remembers of an ended request (#3240), for the ends
//! `routed_path_no_hold_tests` leaves out: a send that failed, a segment
//! timer shorter than the APDU timeout, a reason 4 that may have been an
//! earlier request's; how long a full table keeps it; and that a request
//! answered on its first frame reads no clock. All on paused time.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bacnet_encoding::apdu::{Apdu, ComplexAck};
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::error::Error;
use bytes::Bytes;
use tokio::sync::mpsc;
use tokio::time::{Duration, Instant, sleep, timeout};

use super::routed_path_answered_tests::{
    DADR, LARGE, Path, ROUTER, SMALL, WINDOW, timed_out, too_long,
};
use super::routed_path_limit_tests::{DNET, SentFrame, inject_apdu};
use super::routed_path_limits::frames::clock_reads;
use super::routed_path_no_hold_tests::{DEFAULTS, NO_ROUTE, ONE_TRY, Timing, refused, taken};
use super::{BACnetClient, ClientConfig, RequestSettings, Station};

impl Path {
    /// A path limited to 1497 octets on a link whose send number `failing`,
    /// from 1, reaches the wire and fails with `error` all the same.
    async fn with_failing_send(timing: Timing, failing: usize, error: fn() -> Error) -> Self {
        let (inbound, inbound_rx) = mpsc::channel(64);
        let (outbound_tx, outbound) = mpsc::unbounded_channel();
        let sends = AtomicUsize::new(0);
        let transport = TestTransport::builder()
            .local_mac(&[1])
            .inbound(inbound_rx)
            .egress_limit(1486)
            .on_send(move |frame| {
                let _ = outbound_tx.send(SentFrame {
                    npdu: frame.npdu,
                    destination: frame.mac,
                });
                let failed = sends.fetch_add(1, Ordering::Relaxed) + 1 == failing;
                async move { if failed { Err(error()) } else { Ok(()) } }
            })
            .build();
        let client = BACnetClient::start(timing.config(), transport)
            .await
            .unwrap();
        client
            .configure_routed_path_max_npdu(&ROUTER, DNET, 1497)
            .unwrap();
        Self {
            client: Arc::new(client),
            inbound,
            outbound,
        }
    }

    /// A smaller request sent now goes out at once, and neither a refusal
    /// for having no route nor a reason 4 ends it before its answer.
    async fn next_ignores_refusals(&mut self) {
        let from = Instant::now();
        let drops = self.client.too_long_reject_drops();
        let task = self.request(SMALL, 0x42);
        let frame = self.next_frame().await;
        assert_eq!(from.elapsed(), Duration::ZERO, "the next goes at once");
        self.refuse(NO_ROUTE).await;
        self.reject().await;
        taken().await;
        assert!(!task.is_finished(), "ended by an earlier frame's refusal");
        assert_eq!(self.client.too_long_reject_drops(), drops + 1);
        self.ack(frame.invoke_id).await;
        assert!(task.await.unwrap().unwrap().is_empty());
    }

    /// The refusal of a request sent now, after its one frame.
    async fn refused_now(&mut self) -> bool {
        let task = self.request(1, 0x43);
        self.next_frame().await;
        self.refuse(NO_ROUTE).await;
        refused(task.await.unwrap()).single_frame
    }
}

/// A send that fails may have put its frame on the wire, the first one or
/// a retry: the next request goes at once, and for one APDU timeout the
/// refusals that may be for that frame end nothing. After that they do, and
/// for the rest of the window a refused request may have reached its
/// device. A link whose send fails by running out of time is no request
/// that timed out: its frame has only just gone.
#[tokio::test(start_paused = true)]
async fn a_failed_send_leaves_its_frame_on_record() {
    let failed: fn() -> Error = || Error::Transport(std::io::Error::other("send failed"));
    let out_of_time: fn() -> Error = || Error::Timeout(Duration::from_secs(60));
    for (timing, failing, error) in [
        (DEFAULTS, 1, failed),
        (DEFAULTS, 2, failed),
        (DEFAULTS, 2, out_of_time),
        (ONE_TRY, 1, failed),
    ] {
        let mut path = Path::with_failing_send(timing, failing, error).await;
        let task = path.request(LARGE, 0x41);
        for _ in 0..failing {
            path.next_frame().await;
        }
        let result = task.await.unwrap();
        assert!(
            result.is_err() && !timed_out(result),
            "ended by its failed send"
        );
        let ended = Instant::now();
        path.next_ignores_refusals().await;
        sleep(timing.timeout - ended.elapsed() - Duration::from_millis(1)).await;
        path.next_ignores_refusals().await;

        // The timeout is over, and with no retries the window with it.
        let window_over = timing.retries == 0;
        assert_eq!(path.refused_now().await, window_over, "{timing:?}");
        path.stop().await;
    }
}

/// The same for a segment, the first or a later one: a send that ran out
/// of time, however long it took, is no wait for an answer that did.
#[tokio::test(start_paused = true)]
async fn a_failed_send_of_a_segment_leaves_its_frame_on_record() {
    let out_of_time: fn() -> Error = || Error::Timeout(Duration::from_secs(60));
    for timing in [DEFAULTS, ONE_TRY] {
        for failing in [1, 2] {
            let mut path = Path::with_failing_send(timing, failing, out_of_time).await;
            let task = path.request(3_000, 0x41);
            let first = path.next_frame().await;
            assert!(first.segmented && first.more_follows);
            if failing == 2 {
                path.segment_ack(first.invoke_id, 0).await;
                assert_eq!(path.next_frame().await.sequence_number, Some(1));
            }
            let result = task.await.unwrap();
            assert!(
                matches!(result, Err(Error::Timeout(_))),
                "ended by its failed send: {result:?}"
            );
            let ended = Instant::now();
            path.next_ignores_refusals().await;
            sleep(timing.timeout - ended.elapsed() - Duration::from_millis(1)).await;
            path.next_ignores_refusals().await;
            assert_eq!(path.refused_now().await, timing.retries == 0, "{timing:?}");
            path.stop().await;
        }
    }
}

/// A segmented request the device answers sent several frames with no
/// retry. For the window the refusals with no size end no other request,
/// and a reason 4 no smaller one. Once it is over a refusal is the next
/// request's own.
#[tokio::test(start_paused = true)]
async fn a_segmented_request_with_an_answer_leaves_its_frames_on_record() {
    for timing in [DEFAULTS, ONE_TRY] {
        let mut path = Path::at(timing, Some(300)).await;
        let task = path.request(600, 0x41);
        let first = path.next_frame().await;
        assert!(first.segmented && first.more_follows);
        path.finish_segmented(first, 289).await;
        assert!(task.await.unwrap().unwrap().is_empty());
        let ended = Instant::now();
        path.next_ignores_refusals().await;
        sleep(timing.window() - ended.elapsed() - Duration::from_millis(1)).await;
        path.next_ignores_refusals().await;
        assert!(path.refused_now().await, "after the window, {timing:?}");
        path.stop().await;
    }
}

/// A request whose segmented answer stopped arriving ran out of time four
/// segment timeouts after the last segment. It timed out like one with no
/// answer: the next request goes at once, and a refusal is its own, though
/// for the window it may have reached its device.
#[tokio::test(start_paused = true)]
async fn a_request_whose_segmented_answer_stalled_timed_out_like_any_other() {
    for timing in [DEFAULTS, ONE_TRY] {
        let mut path = Path::at(timing, None).await;
        let client = Arc::clone(&path.client);
        let task = tokio::spawn(async move {
            client
                .confirmed_request(
                    &Station::routed(&ROUTER, DNET, &DADR),
                    ConfirmedServiceChoice::READ_PROPERTY,
                    &[0x0C, 0x00, 0x00, 0x00, 0x00, 0x19, 0x55],
                )
                .await
        });
        let request = path.next_frame().await;
        inject_apdu(
            &path.inbound,
            &ROUTER,
            Some((DNET, &DADR)),
            Apdu::ComplexAck(ComplexAck {
                segmented: true,
                more_follows: true,
                invoke_id: request.invoke_id,
                sequence_number: Some(0),
                proposed_window_size: Some(1),
                service_choice: ConfirmedServiceChoice::READ_PROPERTY,
                service_ack: Bytes::from_static(&[0x0C; 16]),
            }),
        )
        .await;
        let answered = Instant::now();
        // The client's SegmentACK, and then silence.
        path.outbound.recv().await.unwrap();
        assert!(timed_out(task.await.unwrap()));
        assert_eq!(answered.elapsed(), 4 * timing.timeout);
        assert!(!path.refused_at_once().await.single_frame);
        path.stop().await;
    }
}

/// A caller that gives its requests less time than the APDU timeout, gave
/// one up and sends the next ones back to back never hears that the router
/// has no route: each request it drops has the refusals with no size
/// ignored for another APDU timeout. A request that runs for longer hears
/// it at its retry. This pins what the rules lead to today, not what serves
/// such a caller best.
#[tokio::test(start_paused = true)]
async fn a_caller_with_a_deadline_under_the_apdu_timeout_never_hears_a_refusal() {
    let deadline = Duration::from_secs(5);
    let mut path = Path::at(DEFAULTS, None).await;
    // Silence first, so the caller drops this one with a frame out.
    path.dropped(1).await;
    for _ in 0..8 {
        let started = Instant::now();
        let client = Arc::clone(&path.client);
        let call = tokio::spawn(async move {
            let to = Station::routed(&ROUTER, DNET, &DADR);
            let write = ConfirmedServiceChoice::WRITE_PROPERTY;
            timeout(deadline, client.confirmed_request(&to, write, &[0x42])).await
        });
        path.next_frame().await;
        path.refuse(NO_ROUTE).await;
        assert!(call.await.unwrap().is_err(), "the deadline ended it");
        assert_eq!(started.elapsed(), deadline);
    }

    let started = Instant::now();
    let task = path.request(1, 0x43);
    for _ in 0..2 {
        path.next_frame().await;
        path.refuse(NO_ROUTE).await;
    }
    assert!(!refused(task.await.unwrap()).single_frame);
    assert_eq!(started.elapsed(), DEFAULTS.timeout);
    path.stop().await;
}

/// A segmented request that ran out of time on a segment timer shorter
/// than the APDU timeout had its last frame out for less than that: until
/// one APDU timeout after its end a refusal may be for that frame.
#[tokio::test(start_paused = true)]
async fn a_short_segment_timeout_ends_a_request_sooner_than_a_refusal_is_waited_for() {
    let config = ClientConfig {
        requests: RequestSettings::new()
            .with_apdu_timeout(Duration::from_secs(3))
            .with_segment_timeout(Duration::from_secs(1))
            .with_apdu_retries(0),
        ..ClientConfig::default()
    };
    let mut path = Path::new(config, Some(300)).await;
    let started = Instant::now();
    let task = path.request(600, 0x41);
    assert!(path.next_frame().await.segmented);
    assert!(timed_out(task.await.unwrap()));
    assert_eq!(started.elapsed(), Duration::from_secs(1));
    path.next_ignores_refusals().await;
    path.stop().await;
}

/// At the default, the segment timeout is the APDU timeout, and a segmented
/// request with no answer to its first segment timed out like any other:
/// the next refusal is taken at once.
#[tokio::test(start_paused = true)]
async fn a_segmented_request_with_no_answer_timed_out_like_any_other() {
    for timing in [DEFAULTS, ONE_TRY] {
        let mut path = Path::at(timing, Some(300)).await;
        let task = path.request(600, 0x41);
        for _ in 0..=timing.retries {
            assert!(path.next_frame().await.segmented);
        }
        assert!(timed_out(task.await.unwrap()));
        assert!(!path.refused_at_once().await.single_frame);
        path.stop().await;
    }
}

/// A request as large as an unanswered one takes a reason 4 that may have
/// been that one's, so its own frame may still draw another: it keeps a
/// smaller request from ending after the unanswered request's window has
/// passed. When every earlier frame is within the 228-octet floor, the
/// reason 4 can only be its own, and nothing is remembered.
#[tokio::test(start_paused = true)]
async fn a_reason_4_that_may_be_an_earlier_requests_leaves_its_frame_on_record() {
    for (earlier, in_doubt) in [(LARGE, true), (1, false)] {
        let mut path = Path::at(DEFAULTS, Some(1497)).await;
        path.unanswered(DEFAULTS, earlier).await;
        sleep(WINDOW - Duration::from_millis(10)).await;
        let task = path.request(LARGE, 0x42);
        path.next_frame().await;
        path.reject().await;
        assert!(too_long(task.await.unwrap()));

        // The unanswered request's window is over.
        sleep(Duration::from_millis(20)).await;
        let task = path.request(SMALL, 0x43);
        let frame = path.next_frame().await;
        path.reject().await;
        taken().await;
        assert_eq!(task.is_finished(), !in_doubt, "after {earlier} octets");
        if in_doubt {
            path.ack(frame.invoke_id).await;
            assert!(task.await.unwrap().unwrap().is_empty());
        } else {
            assert!(too_long(task.await.unwrap()));
        }
        path.stop().await;
    }
}

/// A request the device answers on its first frame reads no clock for its
/// path, not even while the path remembers an earlier request's frames.
/// One answered on its retry reads it once, to remember its own.
#[tokio::test(start_paused = true)]
async fn a_request_answered_on_its_first_frame_reads_no_clock() {
    let mut path = Path::at(DEFAULTS, None).await;
    let before = clock_reads();
    for _ in 0..3 {
        path.next_goes_out_after(1, Duration::ZERO, 217).await;
    }
    assert_eq!(clock_reads(), before, "on a path with nothing remembered");

    path.answered_on_retry(1).await;
    assert_eq!(clock_reads(), before + 1);
    for _ in 0..3 {
        path.next_goes_out_after(1, Duration::ZERO, 217).await;
    }
    assert_eq!(clock_reads(), before + 1, "while the path remembers one");
    path.stop().await;
}
