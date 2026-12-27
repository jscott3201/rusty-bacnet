//! A request that got no answer doesn't hold up its path (#3240). The next
//! request to the same network through the same router goes out at once,
//! whatever its size, and the refusals that may still come for the earlier
//! one's frames are told from its own: a reason 4 by size, any other reason
//! by time. While such a refusal may still come, a request a router refuses
//! never says that the device did not get it.
//!
//! Every rule is tested on paused time at two timings: the defaults, 6 s
//! and 3 retries, and 3 s with no retries.

use std::sync::Arc;

use bacnet_npdu::{NetworkMessageType, RejectMessageReason};
use bacnet_types::error::{Error, NetworkReject};
use bytes::Bytes;
use tokio::time::{Duration, Instant, sleep};

use super::routed_path_answered_tests::{LARGE, Path, ROUTER, SMALL, timed_out, too_long};
use super::routed_path_limit_tests::{DNET, inject_control, routed_request};
use super::routed_path_listing_tests::listed;
use super::{ClientConfig, RequestSettings};

/// A client's request timer and its retries.
#[derive(Clone, Copy, Debug)]
pub(super) struct Timing {
    pub(super) timeout: Duration,
    pub(super) retries: u8,
}

pub(super) const DEFAULTS: Timing = Timing {
    timeout: Duration::from_secs(6),
    retries: 3,
};

pub(super) const ONE_TRY: Timing = Timing {
    timeout: Duration::from_secs(3),
    retries: 0,
};

const TIMINGS: [Timing; 2] = [DEFAULTS, ONE_TRY];

pub(super) const NO_ROUTE: RejectMessageReason = RejectMessageReason::NOT_DIRECTLY_CONNECTED;

/// 213 octets of service data: a 228-octet forwarded NPDU, the largest a
/// client believes no reason 4 for (#2665).
const FLOOR: usize = 213;

impl Timing {
    pub(super) fn config(self) -> ClientConfig {
        ClientConfig {
            requests: RequestSettings::new()
                .with_apdu_timeout(self.timeout)
                .with_apdu_retries(self.retries),
            ..ClientConfig::default()
        }
    }

    /// How long a request with no answer runs, and how long its frames may
    /// still draw a refusal once it ended.
    pub(super) fn window(self) -> Duration {
        self.timeout * (u32::from(self.retries) + 1)
    }
}

/// Time for the client to take what the test put on its link.
pub(super) async fn taken() {
    sleep(Duration::from_millis(1)).await;
}

impl Path {
    pub(super) async fn at(timing: Timing, max_npdu: Option<u16>) -> Self {
        Self::new(timing.config(), max_npdu).await
    }

    /// The path's router refuses a message to its network for `reason`.
    pub(super) async fn refuse(&self, reason: RejectMessageReason) {
        let [high, low] = DNET.to_be_bytes();
        inject_control(
            &self.inbound,
            &ROUTER,
            NetworkMessageType::REJECT_MESSAGE_TO_NETWORK,
            &[reason.to_raw(), high, low],
        )
        .await;
    }

    /// A request of `octets` gets no answer: returns when it has timed out.
    pub(super) async fn unanswered(&mut self, timing: Timing, octets: usize) {
        let from = Instant::now();
        let task = self.request(octets, 0x41);
        for _ in 0..=timing.retries {
            self.next_frame().await;
        }
        assert!(timed_out(task.await.unwrap()), "{timing:?}");
        assert_eq!(from.elapsed(), timing.window(), "{timing:?}");
    }

    /// A request of `octets` is dropped by its caller 100 ms after its
    /// first frame.
    pub(super) async fn dropped(&mut self, octets: usize) {
        let task = self.request(octets, 0x41);
        self.next_frame().await;
        sleep(Duration::from_millis(100)).await;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
    }

    /// A request sent now goes out at once in one frame, which the router
    /// refuses for having no route: the request ends there and then.
    pub(super) async fn refused_at_once(&mut self) -> NetworkReject {
        let from = Instant::now();
        let task = self.request(1, 0x42);
        self.next_frame().await;
        taken().await;
        self.refuse(NO_ROUTE).await;
        let reject = refused(task.await.unwrap());
        assert_eq!(from.elapsed(), Duration::from_millis(1), "told at once");
        reject
    }
}

pub(super) fn refused(result: Result<Bytes, Error>) -> NetworkReject {
    match result {
        Err(Error::NetworkRejected(reject)) => *reject,
        other => panic!("expected the router's refusal, got {other:?}"),
    }
}

/// The first two rows of the issue's table: after a request with no answer,
/// small or of 315 octets on a path set to 1497, a small one goes out at
/// once. It used to wait another request budget.
#[tokio::test(start_paused = true)]
async fn the_next_request_goes_at_once_after_one_with_no_answer() {
    for timing in TIMINGS {
        for (octets, max_npdu, max_apdu) in [(1, None, 217), (LARGE, Some(1497), 1476)] {
            let mut path = Path::at(timing, max_npdu).await;
            path.unanswered(timing, octets).await;
            path.next_goes_out_after(1, Duration::ZERO, max_apdu).await;
            path.stop().await;
        }
    }
}

/// The third row: the router starts to refuse the network just after a
/// request timed out, and 8 requests follow each other. Each is told at
/// once, after its one frame.
#[tokio::test(start_paused = true)]
async fn a_router_that_starts_to_refuse_after_a_timeout_ends_every_request_at_once() {
    for timing in TIMINGS {
        let mut path = Path::at(timing, None).await;
        path.unanswered(timing, 1).await;
        for _ in 0..8 {
            assert_eq!(path.refused_at_once().await.reason, NO_ROUTE);
        }
        path.stop().await;
    }
}

/// A reason 4 that comes after an unanswered 315-octet frame may be for it.
/// A request of 228 octets or fewer, and one of 235, run on past it to the
/// device's answer, and the path learns nothing. One of 315 can't pass
/// either, whichever frame the refusal was for: it ends as too long and the
/// path learns 314.
#[tokio::test(start_paused = true)]
async fn a_reason_4_after_a_request_with_no_answer_is_judged_by_size() {
    for timing in TIMINGS {
        for (octets, below_floor, by_size) in [(1, 1, 0), (FLOOR, 1, 0), (SMALL, 0, 1)] {
            let mut path = Path::at(timing, Some(1497)).await;
            path.unanswered(timing, LARGE).await;
            let task = path.request(octets, 0x42);
            let frame = path.next_frame().await;
            path.reject().await;
            taken().await;
            assert!(!task.is_finished(), "ended at {octets} octets, {timing:?}");
            assert_eq!(
                (
                    path.client.below_minimum_reject_drops(),
                    path.client.too_long_reject_drops()
                ),
                (below_floor, by_size)
            );
            path.ack(frame.invoke_id).await;
            assert!(task.await.unwrap().unwrap().is_empty());
            assert_eq!(path.client.routed_path_limits()[0].learned_max_npdu, None);
            path.stop().await;
        }

        let mut path = Path::at(timing, Some(1497)).await;
        path.unanswered(timing, LARGE).await;
        let task = path.request(LARGE, 0x42);
        path.next_frame().await;
        path.reject().await;
        assert!(too_long(task.await.unwrap()));
        assert_eq!(path.client.too_long_reject_drops(), 0);
        assert_eq!(
            path.client.routed_path_limits(),
            [listed(Some(1497), Some(314), false)]
        );
        path.stop().await;
    }
}

/// A refusal right after a dropped request may be for its frame, which had
/// been out for 100 ms: the next request goes out at once and is not ended
/// by it. One APDU timeout after the drop it is the next request's own: its
/// retry draws the same refusal and ends it. With no retries that request
/// ends by its timeout, and the one after it is told at once.
#[tokio::test(start_paused = true)]
async fn a_refusal_after_a_dropped_request_does_not_end_the_next_one() {
    for timing in TIMINGS {
        let mut path = Path::at(timing, None).await;
        path.dropped(1).await;
        let sent = Instant::now();
        let task = path.request(1, 0x42);
        let first = path.next_frame().await;
        assert_eq!(sent.elapsed(), Duration::ZERO, "the next goes at once");
        assert_eq!(first.service_request.as_ref(), [0x42]);
        path.refuse(NO_ROUTE).await;
        taken().await;
        assert!(
            !task.is_finished(),
            "ended by a refusal that may be another's"
        );
        if timing.retries == 0 {
            assert!(timed_out(task.await.unwrap()));
            assert_eq!(sent.elapsed(), timing.timeout);
            assert!(!path.refused_at_once().await.single_frame);
        } else {
            let retry = path.next_frame().await;
            assert_eq!(sent.elapsed(), timing.timeout);
            assert_eq!(retry.invoke_id, first.invoke_id);
            path.refuse(NO_ROUTE).await;
            let reject = refused(task.await.unwrap());
            assert_eq!(sent.elapsed(), timing.timeout, "ended by its own");
            assert!(!reject.single_frame);
        }
        path.stop().await;
    }
}

/// While a refusal may still be for an earlier request's frame, a request
/// refused after one frame says that the device may have received it. Once
/// the window is over, the unanswered request's own or that of one refused
/// in it, it says again that the device never did.
#[tokio::test(start_paused = true)]
async fn a_refusal_in_the_window_says_the_device_may_have_the_request() {
    for timing in TIMINGS {
        for dropped in [false, true] {
            let mut path = Path::at(timing, None).await;
            if dropped {
                path.dropped(1).await;
                sleep(timing.timeout).await;
            } else {
                path.unanswered(timing, 1).await;
            }
            // With no retries, one timeout after a drop is the whole window.
            let open = timing.window() > timing.timeout || !dropped;
            let reject = path.refused_at_once().await;
            assert_eq!(reject.single_frame, !open, "{timing:?}, {dropped}");
            let says = if open {
                "the request may have reached the device"
            } else {
                "the request never reached the device"
            };
            assert!(reject.to_string().ends_with(says), "{reject}");

            sleep(timing.window()).await;
            let reject = path.refused_at_once().await;
            assert!(reject.single_frame, "after the window, {timing:?}");

            path.unanswered(timing, 1).await;
            sleep(timing.window()).await;
            assert!(path.refused_at_once().await.single_frame);
            path.stop().await;
        }
    }
}

/// A busy reject (reason 2) keeps the same times. After a request that
/// timed out it is the next one's, whose timeout names the router. Within
/// one APDU timeout of a dropped request it is no one's, and after that it
/// is the next one's again.
#[tokio::test(start_paused = true)]
async fn a_busy_reject_names_the_router_at_the_same_times() {
    for timing in TIMINGS {
        let mut path = Path::at(timing, None).await;
        path.unanswered(timing, 1).await;
        let busy = async |path: &mut Path, at_frame: u8| {
            let task = path.request(1, 0x42);
            for frame in 0..=timing.retries {
                path.next_frame().await;
                if frame == at_frame {
                    path.refuse(RejectMessageReason::ROUTER_BUSY).await;
                }
            }
            task.await.unwrap()
        };
        let named = |result| match result {
            Err(Error::RouterBusyTimeout(busy)) => busy.network == DNET && !busy.single_frame,
            _ => false,
        };
        assert!(named(busy(&mut path, 0).await), "after a timeout");

        path.dropped(1).await;
        assert!(timed_out(busy(&mut path, 0).await), "after a drop");
        path.dropped(1).await;
        if timing.retries > 0 {
            assert!(named(busy(&mut path, 1).await), "at the retry");
        }
        path.stop().await;
    }
}

/// A segmented request its caller drops after the device took its first
/// segment follows the same rules: the next request goes out at once, a
/// refusal within one APDU timeout is not its own, and a reason 4 is judged
/// by the size of the segments.
#[tokio::test(start_paused = true)]
async fn a_segmented_request_dropped_in_the_middle_follows_the_same_rules() {
    for timing in TIMINGS {
        // Segments of 300 octets of NPDU at the most.
        let mut path = Path::at(timing, Some(300)).await;
        let task = path.request(1000, 0x41);
        let first = path.next_frame().await;
        assert!(first.segmented && first.more_follows);
        path.segment_ack(first.invoke_id, 0).await;
        let second = path.next_frame().await;
        assert!(second.sequence_number == Some(1) && second.more_follows);
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());

        // 235 octets: under the segments' 300.
        let sent = Instant::now();
        let task = path.request(SMALL, 0x42);
        let frame = path.next_frame().await;
        assert_eq!(sent.elapsed(), Duration::ZERO);
        path.refuse(NO_ROUTE).await;
        path.reject().await;
        taken().await;
        assert!(!task.is_finished(), "{timing:?}");
        assert_eq!(path.client.too_long_reject_drops(), 1);
        path.ack(frame.invoke_id).await;
        assert!(task.await.unwrap().unwrap().is_empty());

        // One as large takes the reason 4.
        let task = path.request(600, 0x43);
        let first = path.next_frame().await;
        assert_eq!(first.service_request.len(), 283);
        path.reject().await;
        assert!(too_long(task.await.unwrap()));
        assert_eq!(
            path.client.routed_path_limits(),
            [listed(Some(300), Some(299), false)]
        );
        path.stop().await;
    }
}

/// Two devices behind one router, one of them silent: a request to the
/// other waits only while one to the silent device is out, and goes the
/// moment that one times out.
#[tokio::test(start_paused = true)]
async fn a_silent_device_delays_its_neighbour_only_while_its_request_is_out() {
    const SILENT: u8 = 7;
    for timing in TIMINGS {
        let mut path = Path::at(timing, None).await;
        for _ in 0..3 {
            let silent = routed_request(
                Arc::clone(&path.client),
                ROUTER.to_vec(),
                DNET,
                vec![SILENT],
                vec![0x41],
            );
            let started = Instant::now();
            path.next_frame().await;
            let neighbour = path.request(1, 0x42);
            for _ in 0..timing.retries {
                assert_eq!(path.next_frame().await.service_request.as_ref(), [0x41]);
            }
            let frame = path.next_frame().await;
            assert_eq!(frame.service_request.as_ref(), [0x42]);
            assert_eq!(started.elapsed(), timing.window(), "{timing:?}");
            path.ack(frame.invoke_id).await;
            assert!(neighbour.await.unwrap().unwrap().is_empty());
            assert!(timed_out(silent.await.unwrap()));
            // And while none is out, not at all.
            for _ in 0..3 {
                path.next_goes_out_after(1, Duration::ZERO, 217).await;
            }
        }
        path.stop().await;
    }
}

/// A late refusal for a request that timed out ends the next one, whose own
/// frame may then draw another. That one, taken by the request after it
/// once the first window has passed, still doesn't say that the device
/// never got that request.
#[tokio::test(start_paused = true)]
async fn a_request_refused_in_the_window_leaves_its_own_frame_in_doubt() {
    for timing in TIMINGS {
        let mut path = Path::at(timing, None).await;
        path.unanswered(timing, 1).await;
        sleep(timing.window() - Duration::from_millis(10)).await;
        // For the unanswered request's frame.
        assert!(!path.refused_at_once().await.single_frame);
        sleep(Duration::from_millis(20)).await;
        // For the frame of the request that refusal ended.
        assert!(!path.refused_at_once().await.single_frame);
        path.stop().await;
    }
}

/// After an answered request the refusals with no size stay ignored for
/// the whole window, as before, and a request that times out in that time
/// doesn't make it longer: the next one is told at once.
#[tokio::test(start_paused = true)]
async fn a_timeout_does_not_lengthen_an_answered_requests_window() {
    let mut path = Path::at(DEFAULTS, None).await;
    path.answered_on_retry(1).await;
    let task = path.request(1, 0x42);
    for _ in 0..4 {
        path.next_frame().await;
        path.refuse(NO_ROUTE).await;
    }
    assert!(timed_out(task.await.unwrap()));
    assert!(!path.refused_at_once().await.single_frame);
    path.stop().await;
}
