//! After a request that was dropped or cut off, a path ignores one refusal
//! with no size, and the next one ends the request on the path (#3252). A
//! caller that gives its requests less time than the APDU timeout therefore
//! hears that the router refuses the network at the second refusal at the
//! latest, as long as no device behind the path answers in between and no
//! request answered after several frames is still remembered.
//!
//! On the wire and on paused time. The router's refusals name the network
//! and no request, so a test counts the calls that end with one and says
//! after how long. The rule as a value is in `routed_path_frames_tests`.

use std::sync::Arc;

use bacnet_npdu::{NetworkMessageType, RejectMessageReason};
use bacnet_transport::port::ReceivedNpdu;
use bacnet_types::enums::{ConfirmedServiceChoice, UnconfirmedServiceChoice};
use bacnet_types::error::Error;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{Duration, Instant, sleep, sleep_until, timeout};

use crate::client::routed_path_answered_tests::{
    DADR, LARGE, Path, ROUTER, SMALL, WINDOW, timed_out,
};
use crate::client::routed_path_limit_tests::{
    DNET, confirmed_request, inject_control, routed_request,
};
use crate::client::routed_path_limits::frames::clock_reads;
use crate::client::routed_path_no_hold_tests::{
    DEFAULTS, NO_ROUTE, ONE_TRY, Timing, refused, taken,
};
use crate::client::{ClientConfig, RequestSettings, Station};

/// Another router on the client's link.
const OTHER_ROUTER: [u8; 1] = [9];
const BUSY: RejectMessageReason = RejectMessageReason::ROUTER_BUSY;
const SECOND: Duration = Duration::from_secs(1);
const AT_ONCE: Duration = Duration::ZERO;

/// How a call ended.
#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    /// Its caller's deadline passed.
    GivenUp,
    TimedOut,
    Refused {
        single_frame: bool,
    },
}

/// A refusal that says the device may have the request.
const REFUSED: End = End::Refused {
    single_frame: false,
};

/// `router` refuses a message to the network: it has no route.
async fn refuse_through(inbound: &mpsc::Sender<ReceivedNpdu>, router: &[u8]) {
    let [high, low] = DNET.to_be_bytes();
    let payload = [NO_ROUTE.to_raw(), high, low];
    let reject = NetworkMessageType::REJECT_MESSAGE_TO_NETWORK;
    inject_control(inbound, router, reject, &payload).await;
}

impl Path {
    /// A request of `octets` whose caller drops it after `deadline`. The
    /// router refuses each of its frames after `refuses`, or says nothing.
    /// Returns how it ended, after how long, and how many frames it sent.
    async fn call(
        &mut self,
        octets: usize,
        deadline: Duration,
        refuses: Option<Duration>,
    ) -> (End, Duration, u32) {
        let started = Instant::now();
        let client = Arc::clone(&self.client);
        let mut call = tokio::spawn(async move {
            let to = Station::routed(&ROUTER, DNET, &DADR);
            let data = vec![0x42; octets];
            let write = ConfirmedServiceChoice::WRITE_PROPERTY;
            timeout(deadline, client.confirmed_request(&to, write, &data)).await
        });
        let mut frames = 0;
        loop {
            tokio::select! {
                biased;
                ended = &mut call => {
                    let end = match ended.unwrap() {
                        Err(_) => End::GivenUp,
                        Ok(Err(Error::NetworkRejected(reject))) => End::Refused {
                            single_frame: reject.single_frame,
                        },
                        Ok(result) => {
                            assert!(timed_out(result));
                            End::TimedOut
                        }
                    };
                    return (end, started.elapsed(), frames);
                }
                _ = self.next_frame() => {
                    frames += 1;
                    if let Some(after) = refuses {
                        let inbound = self.inbound.clone();
                        tokio::spawn(async move {
                            sleep(after).await;
                            refuse_through(&inbound, &ROUTER).await;
                        });
                    }
                }
            }
        }
    }

    /// A refusal now is not taken for the request on the path, `task`.
    async fn ignores<T>(&self, task: &JoinHandle<T>, reason: RejectMessageReason) {
        self.refuse(reason).await;
        taken().await;
        assert!(!task.is_finished(), "ended by reason {}", reason.to_raw());
    }

    /// After a request that was cut off, a request sent now has one refusal
    /// ignored and is ended by the next.
    async fn ignores_one(&mut self) {
        let task = self.request(1, 0x43);
        self.next_frame().await;
        self.ignores(&task, NO_ROUTE).await;
        self.refuse(NO_ROUTE).await;
        assert!(!refused(task.await.unwrap()).single_frame);
    }
}

/// Calls for ten minutes, one every `every`, each dropped at `deadline`. The
/// router says nothing to the first and refuses each frame of the others
/// after `late`. Returns how many heard it, of how many, and the most in a
/// row after the first that did not. A refused call must say that the device
/// may have it while an earlier call's frame is remembered, and that the
/// device never got it otherwise.
async fn ten_minutes(
    timing: Timing,
    deadline: Duration,
    every: Duration,
    late: Duration,
) -> (usize, usize, usize) {
    let mut path = Path::at(timing, None).await;
    let begun = Instant::now();
    let (mut heard, mut calls) = (0, 1);
    let (mut missed, mut most_missed) = (0, 0);
    assert_eq!(path.call(1, deadline, None).await.0, End::GivenUp);
    let mut remembered_until = Instant::now() + timing.window();
    loop {
        sleep_until(begun + every * calls as u32).await;
        if begun.elapsed() >= 600 * SECOND {
            break;
        }
        calls += 1;
        match path.call(1, deadline, Some(late)).await.0 {
            End::GivenUp => missed += 1,
            End::Refused { single_frame } => {
                (heard, missed) = (heard + 1, 0);
                let own = Instant::now() >= remembered_until;
                assert_eq!(single_frame, own, "call {calls}, {deadline:?}, {every:?}");
                if own {
                    // Refused for its one frame: nothing is remembered of it.
                    continue;
                }
            }
            other => panic!("{other:?}"),
        }
        remembered_until = Instant::now() + timing.window();
        most_missed = most_missed.max(missed);
    }
    path.stop().await;
    (heard, calls, most_missed)
}

/// Calls with a deadline under the APDU timeout, one after another, and a
/// router that starts to refuse the network at the second: the refusal that
/// comes to it may be for the first, and every call after it ends at once.
#[tokio::test(start_paused = true)]
async fn a_caller_with_a_short_deadline_hears_the_refusal_at_the_third_call() {
    for (timing, deadline) in [(DEFAULTS, 5 * SECOND), (ONE_TRY, 2 * SECOND)] {
        let mut path = Path::at(timing, None).await;
        let silent = path.call(1, deadline, None).await;
        assert_eq!(silent, (End::GivenUp, deadline, 1));
        let ignored = path.call(1, deadline, Some(AT_ONCE)).await;
        assert_eq!(ignored, (End::GivenUp, deadline, 1));
        for _ in 0..8 {
            let told = path.call(1, deadline, Some(AT_ONCE)).await;
            assert_eq!(told, (REFUSED, AT_ONCE, 1), "{timing:?}");
        }
        path.stop().await;
    }
}

/// The same calls with pauses between them, for ten minutes. However they
/// are spaced, one call at the most misses the refusal, the first that draws
/// one, and none after it: never two in a row. At 11 s that call starts an
/// APDU timeout after the first was dropped, and hears it too.
#[tokio::test(start_paused = true)]
async fn however_calls_are_spaced_no_two_in_a_row_miss_the_refusal() {
    for (every, heard, calls) in [
        (5, 118, 120),
        (6, 98, 100),
        (7, 84, 86),
        (10, 58, 60),
        (11, 54, 55),
    ] {
        let every = every * SECOND;
        let stream = ten_minutes(DEFAULTS, 5 * SECOND, every, AT_ONCE).await;
        let missed = calls - 1 - heard;
        assert_eq!(stream, (heard, calls, missed), "every {every:?}");
        assert!(missed < 2);
    }
}

/// With no retries the window is one APDU timeout, 3 s, and what the path
/// ignored is known for longer than the frames that asked for it.
#[tokio::test(start_paused = true)]
async fn with_no_retries_no_two_calls_in_a_row_miss_the_refusal_either() {
    for deadline in [500, 1_000, 2_000, 2_900] {
        for every in (3_000..=6_500).step_by(250) {
            let deadline = Duration::from_millis(deadline);
            let every = Duration::from_millis(every);
            let (heard, calls, missed) = ten_minutes(ONE_TRY, deadline, every, AT_ONCE).await;
            let expected = usize::from(every < deadline + ONE_TRY.timeout);
            assert_eq!(missed, expected, "{deadline:?} every {every:?}");
            assert_eq!(heard, calls - 1 - expected, "{deadline:?} every {every:?}");
        }
    }
}

/// A router whose refusal comes 500 ms after the caller gave up: each comes
/// to the next call. The second call has none yet, the third the one that is
/// ignored, and every later one is ended by the refusal of the one before.
#[tokio::test(start_paused = true)]
async fn a_refusal_that_comes_after_the_deadline_is_heard_by_the_next_call() {
    let late = Duration::from_millis(5_500);
    let every = Duration::from_millis(5_100);
    let stream = ten_minutes(DEFAULTS, 5 * SECOND, every, late).await;
    assert_eq!(stream, (115, 118, 2));
}

/// Requests with no deadline that follow one that was dropped: the first
/// hears the refusal at its retry, after an APDU timeout. That one ended
/// after two frames, so it counts as cut off, but the allowance is used:
/// every one after it hears the refusal at once.
#[tokio::test(start_paused = true)]
async fn requests_with_no_deadline_wait_once_after_a_dropped_one() {
    let mut path = Path::at(DEFAULTS, None).await;
    path.dropped(1).await;
    let first = path.call(1, WINDOW, Some(AT_ONCE)).await;
    assert_eq!(first, (REFUSED, DEFAULTS.timeout, 2));
    for _ in 0..8 {
        let told = path.call(1, WINDOW, Some(AT_ONCE)).await;
        assert_eq!(told, (REFUSED, AT_ONCE, 1));
    }
    path.stop().await;
}

/// Segmented requests with a segment timeout under the APDU timeout run out
/// of time before a refusal is taken for theirs. With no retries the third
/// is told at once, as a caller with a short deadline is; with some, the
/// second at its first retry, and the third at once.
#[tokio::test(start_paused = true)]
async fn segmented_requests_that_time_out_early_hear_the_refusal() {
    for (retries, second) in [(0, (End::TimedOut, SECOND, 1)), (3, (REFUSED, SECOND, 2))] {
        let config = ClientConfig {
            requests: RequestSettings::new()
                .with_segment_timeout(SECOND)
                .with_apdu_retries(retries),
            ..ClientConfig::default()
        };
        let mut path = Path::new(config, Some(300)).await;
        let attempts = u32::from(retries) + 1;
        let silent = path.call(600, WINDOW, None).await;
        assert_eq!(silent, (End::TimedOut, attempts * SECOND, attempts));
        assert_eq!(path.call(600, WINDOW, Some(AT_ONCE)).await, second);
        for _ in 0..8 {
            let told = path.call(600, WINDOW, Some(AT_ONCE)).await;
            assert_eq!(told, (REFUSED, AT_ONCE, 1), "{retries} retries");
        }
        path.stop().await;
    }
}

/// The price: a second late refusal ends a request it isn't for, when a
/// first was ignored and no request was answered since. The two can be more
/// than an APDU timeout apart, here up to nearly three, when requests were
/// cut off in between. The error says that the device may have the request.
/// Two timeouts after the last of them one is ignored again.
#[tokio::test(start_paused = true)]
async fn a_second_late_refusal_ends_the_next_request_early() {
    for timing in [DEFAULTS, ONE_TRY] {
        for (tenths, early) in [(10, true), (15, true), (20, true), (28, true), (30, false)] {
            let apart = timing.timeout * tenths / 10;
            let mut path = Path::at(timing, None).await;
            path.dropped(1).await;
            let task = path.request(1, 0x42);
            path.next_frame().await;
            path.ignores(&task, NO_ROUTE).await;
            let first = Instant::now();
            task.abort();
            // One more is dropped nine tenths of a timeout before the second
            // refusal, which may be for it.
            sleep(apart - timing.timeout * 9 / 10).await;
            path.dropped(1).await;
            sleep_until(first + apart).await;
            if early {
                let reject = path.refused_at_once().await;
                assert!(!reject.single_frame, "{timing:?}, {apart:?} apart");
            } else {
                path.ignores_one().await;
            }
            path.stop().await;
        }
    }
}

/// A busy refusal, one for an unknown message and one judged by size end no
/// request here, and the one that is ignored is still to come after them.
/// Below the floor of 228 octets a reason 4 is dropped before its size
/// counts, which leaves it too.
#[tokio::test(start_paused = true)]
async fn a_refusal_that_ends_nothing_leaves_the_allowance() {
    for octets in [SMALL, 1] {
        let mut path = Path::at(DEFAULTS, Some(1497)).await;
        path.dropped(LARGE).await;
        let task = path.request(octets, 0x42);
        path.next_frame().await;
        for _ in 0..3 {
            path.ignores(&task, BUSY).await;
            path.ignores(&task, RejectMessageReason::UNKNOWN_MESSAGE_TYPE)
                .await;
            path.reject().await;
            taken().await;
            assert!(!task.is_finished());
        }
        assert!(!path.client.routed_path_limits.busy_noted(&ROUTER, DNET));
        let drops = (
            path.client.too_long_reject_drops(),
            path.client.below_minimum_reject_drops(),
        );
        assert_eq!(drops, if octets == SMALL { (3, 0) } else { (0, 3) });
        path.ignores(&task, NO_ROUTE).await;
        path.refuse(NO_ROUTE).await;
        assert!(!refused(task.await.unwrap()).single_frame);
        path.stop().await;
    }
}

/// Once the one has come, a busy refusal is the request's own as well: its
/// timeout names the router.
#[tokio::test(start_paused = true)]
async fn a_busy_refusal_counts_once_the_allowance_is_used() {
    let mut path = Path::at(ONE_TRY, None).await;
    path.dropped(1).await;
    let task = path.request(1, 0x42);
    path.next_frame().await;
    path.ignores(&task, NO_ROUTE).await;
    path.ignores(&task, BUSY).await;
    let result = task.await.unwrap();
    assert!(
        matches!(result, Err(Error::RouterBusyTimeout(_))),
        "{result:?}"
    );
    path.stop().await;
}

/// A device's answer gives the allowance back: at once for a request
/// dropped before it, and for the next one dropped. All of it is within one
/// APDU timeout. The answered requests read no clock for it.
#[tokio::test(start_paused = true)]
async fn an_answer_gives_the_allowance_back() {
    for timing in [DEFAULTS, ONE_TRY] {
        let mut path = Path::at(timing, None).await;
        path.dropped(1).await;
        let begun = Instant::now();
        let task = path.request(1, 0x42);
        let frame = path.next_frame().await;
        path.ignores(&task, NO_ROUTE).await;
        let read = clock_reads();
        path.ack(frame.invoke_id).await;
        assert!(task.await.unwrap().unwrap().is_empty());
        for _ in 0..3 {
            path.next_goes_out_after(1, Duration::ZERO, 217).await;
        }
        assert_eq!(clock_reads(), read, "an answered request read the clock");
        path.ignores_one().await;

        path.next_goes_out_after(1, Duration::ZERO, 217).await;
        path.dropped(1).await;
        path.ignores_one().await;

        // And without an answer in between, none.
        path.dropped(1).await;
        assert!(!path.refused_at_once().await.single_frame);
        assert!(begun.elapsed() < timing.timeout);
        path.stop().await;
    }
}

/// While a request that was answered after several frames is remembered
/// every refusal is ignored, and none of them is the one a request dropped
/// in that time has ignored: that one comes after the window.
#[tokio::test(start_paused = true)]
async fn an_answered_requests_window_uses_nothing_up() {
    let mut path = Path::at(DEFAULTS, None).await;
    path.answered_on_retry(1).await;
    let answered = Instant::now();
    sleep_until(answered + WINDOW - 3 * SECOND).await;
    path.dropped(1).await;
    let task = path.request(1, 0x42);
    path.next_frame().await;
    for _ in 0..3 {
        path.ignores(&task, NO_ROUTE).await;
    }
    sleep_until(answered + WINDOW).await;
    path.ignores(&task, NO_ROUTE).await;
    path.refuse(NO_ROUTE).await;
    assert!(!refused(task.await.unwrap()).single_frame);
    path.stop().await;
}

/// Two routers to one network: each path has its own allowance.
#[tokio::test(start_paused = true)]
async fn a_path_through_another_router_has_its_own_allowance() {
    let mut path = Path::at(DEFAULTS, None).await;
    let through_other = |path: &Path| {
        let client = Arc::clone(&path.client);
        routed_request(client, OTHER_ROUTER.to_vec(), DNET, DADR.to_vec(), vec![1])
    };
    path.dropped(1).await;
    let dropped = through_other(&path);
    confirmed_request(path.outbound.recv().await.unwrap(), &OTHER_ROUTER);
    dropped.abort();
    assert!(dropped.await.unwrap_err().is_cancelled());

    let here = path.request(1, 0x42);
    path.next_frame().await;
    let there = through_other(&path);
    confirmed_request(path.outbound.recv().await.unwrap(), &OTHER_ROUTER);
    path.ignores(&here, NO_ROUTE).await;
    refuse_through(&path.inbound, &OTHER_ROUTER).await;
    taken().await;
    assert!(!there.is_finished(), "its own first");
    refuse_through(&path.inbound, &OTHER_ROUTER).await;
    assert!(!refused(there.await.unwrap()).single_frame);
    assert!(!here.is_finished());
    path.refuse(NO_ROUTE).await;
    assert!(!refused(here.await.unwrap()).single_frame);
    path.stop().await;
}

/// Another frame of the client's to that network puts a refusal in doubt
/// (#3244), which changes what the error says and nothing here: the request
/// ends at once, and one dropped after it has its refusal ignored.
#[tokio::test(start_paused = true)]
async fn a_refusal_that_may_be_for_another_frame_leaves_the_allowance() {
    let mut path = Path::at(DEFAULTS, None).await;
    let to = Station::routed(&ROUTER, DNET, &DADR);
    let service = UnconfirmedServiceChoice::UNCONFIRMED_TEXT_MESSAGE;
    let sent = path.client.unconfirmed_request(&to, service, &[1]).await;
    sent.unwrap();
    path.outbound.recv().await.unwrap();
    for _ in 0..3 {
        assert!(!path.refused_at_once().await.single_frame);
    }
    path.dropped(1).await;
    path.ignores_one().await;
    path.stop().await;
}
