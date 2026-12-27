//! A change of a routed path's limit while the path is in use (#2683): it
//! applies at once, ahead of the requests waiting their turn on the path
//! and of one already in flight. What the path remembers of ended requests
//! stays as it was (#3240), a reason 4 that finds no request is discarded,
//! and requests go through the path one at a time, in the order they came.
//! Every test runs on paused time at the client's default timing.

use std::sync::Arc;
use std::time::Duration as StdDuration;

use bacnet_types::error::Error;
use tokio::time::{Duration, Instant, sleep};

use super::ClientConfig;
use super::routed_path_answered_tests::{LARGE, Path, SMALL, WINDOW, timed_out, too_long};
use super::routed_path_limit_tests::DNET;
use super::routed_path_limits::RoutedPathLimits;
use super::routed_path_listing_tests::{ROUTER, listed};
use super::routed_path_no_hold_tests::DEFAULTS;

/// A change of the limit after a timeout applies to the next request, which
/// goes out at once: sized to 480 octets, 469 of APDU, 304 go out whole,
/// where the default would segment them. The change takes back no frame the
/// path remembers: a reason 4 that may be for the unanswered request's 315
/// octets still fails no smaller request, for the rest of its window.
#[tokio::test(start_paused = true)]
async fn a_change_after_a_timeout_applies_at_once_and_the_record_stays() {
    let mut path = Path::at(DEFAULTS, Some(1497)).await;
    path.unanswered(DEFAULTS, LARGE).await;
    path.client
        .configure_routed_path_max_npdu(&ROUTER, DNET, 300)
        .unwrap();
    path.client.clear_routed_path_limit(&ROUTER, DNET).unwrap();
    path.client
        .configure_routed_path_max_npdu(&ROUTER, DNET, 480)
        .unwrap();
    let first = path.next_goes_out_after(LARGE, Duration::ZERO, 469).await;
    assert!(!first.segmented);

    for dropped in 1..=2 {
        let task = path.request(SMALL, 0x42);
        let frame = path.next_frame().await;
        path.reject().await;
        sleep(Duration::from_millis(1)).await;
        assert!(!task.is_finished(), "a change cleared the record");
        assert_eq!(path.client.too_long_reject_drops(), dropped);
        path.ack(frame.invoke_id).await;
        assert!(task.await.unwrap().unwrap().is_empty());
        // The second time, just inside the window.
        sleep(WINDOW - Duration::from_millis(3)).await;
    }
    path.stop().await;
}

/// A limit set while a request waits its turn applies ahead of it. It goes
/// out the moment the request ahead times out, sized to the new limit: 304
/// octets whole, where the old 228 would have sent segments of 217.
#[tokio::test(start_paused = true)]
async fn a_change_applies_ahead_of_a_request_waiting_its_turn() {
    let mut path = Path::at(DEFAULTS, None).await;
    let ahead = path.request(1, 0x41);
    path.next_frame().await;
    let sent = Instant::now();
    let queued = path.request(LARGE, 0x42);
    sleep(Duration::from_millis(1)).await;
    path.client
        .configure_routed_path_max_npdu(&ROUTER, DNET, 480)
        .unwrap();
    assert_eq!(
        path.client.routed_path_limits(),
        [listed(Some(480), None, false)]
    );
    for _ in 0..3 {
        assert_eq!(path.next_frame().await.service_request[0], 0x41);
    }
    let first = path.next_frame().await;
    assert_eq!(sent.elapsed(), WINDOW, "when the request ahead timed out");
    assert!(!first.segmented, "sized by the old limit");
    assert_eq!(first.service_request[0], 0x42);
    path.ack(first.invoke_id).await;
    assert!(queued.await.unwrap().unwrap().is_empty());
    assert!(timed_out(ahead.await.unwrap()));
    path.stop().await;
}

/// Requests waiting behind one with no answer go in the order they came,
/// each the moment the one ahead has timed out and not a window later: with
/// two of them unanswered the third goes 48 s after the first, where the
/// holds made it 96 s.
#[tokio::test(start_paused = true)]
async fn waiters_go_in_order_each_as_the_one_ahead_times_out() {
    let mut path = Path::at(DEFAULTS, None).await;
    let started = Instant::now();
    let mut requests = Vec::new();
    for fill in [0x41, 0x42, 0x43] {
        requests.push(path.request(1, fill));
        // Each has taken its place before the next is made.
        tokio::task::yield_now().await;
    }
    for (turn, fill) in [(0, 0x41), (1, 0x42)] {
        let first = path.next_frame().await;
        assert_eq!(started.elapsed(), turn * WINDOW);
        assert_eq!(first.service_request.as_ref(), [fill]);
        for _ in 0..3 {
            assert_eq!(path.next_frame().await.invoke_id, first.invoke_id);
        }
    }
    let last = path.next_frame().await;
    assert_eq!(started.elapsed(), 2 * WINDOW);
    assert_eq!(last.service_request.as_ref(), [0x43]);
    path.ack(last.invoke_id).await;
    let last = requests.pop().unwrap();
    assert!(last.await.unwrap().unwrap().is_empty());
    for unanswered in requests {
        assert!(timed_out(unanswered.await.unwrap()));
    }
    path.stop().await;
}

/// A request cancelled while it waits its turn sent nothing, so it leaves
/// the path's record as it was: the unanswered request's 315 octets still
/// keep a reason 4 from a smaller one, and the next request still goes the
/// moment the path is free.
#[tokio::test(start_paused = true)]
async fn a_request_cancelled_while_it_waits_leaves_the_record_alone() {
    let mut path = Path::at(DEFAULTS, Some(1497)).await;
    path.unanswered(DEFAULTS, LARGE).await;
    let task = path.request(SMALL, 0x42);
    let frame = path.next_frame().await;
    let cancelled = path.request(400, 0x43);
    sleep(Duration::from_millis(1)).await;
    cancelled.abort();
    assert!(cancelled.await.unwrap_err().is_cancelled());

    path.reject().await;
    sleep(Duration::from_millis(1)).await;
    assert!(!task.is_finished());
    assert_eq!(path.client.too_long_reject_drops(), 1);
    path.ack(frame.invoke_id).await;
    assert!(task.await.unwrap().unwrap().is_empty());

    // Its 415 octets were never sent: 315 are still enough to take one.
    let task = path.request(LARGE, 0x44);
    path.next_frame().await;
    path.reject().await;
    assert!(too_long(task.await.unwrap()));
    path.stop().await;
}

/// A change while a request is in flight applies at once; the request
/// keeps the size it went out at (304 octets whole, under 1497), and a
/// reason 4 for it fails it but teaches nothing: before #2683 it would
/// have learned 314 against the new limit.
#[tokio::test(start_paused = true)]
async fn a_change_while_a_request_is_in_flight_learns_nothing_from_its_reject() {
    let mut path = Path::new(ClientConfig::default(), Some(1497)).await;
    let task = path.request(LARGE, 0x41);
    let frame = path.next_frame().await;
    assert!(!frame.segmented);
    path.client
        .configure_routed_path_max_npdu(&ROUTER, DNET, 480)
        .unwrap();
    path.reject().await;
    assert!(too_long(task.await.unwrap()));
    assert_eq!(
        path.client.routed_path_limits(),
        [listed(Some(480), None, false)]
    );
    path.stop().await;
}

/// A below-minimum reject for a request sized before a change is counted,
/// but doesn't mark the path whose limit was just set.
#[tokio::test(start_paused = true)]
async fn a_below_minimum_reject_sized_before_a_change_leaves_no_mark() {
    let mut path = Path::new(ClientConfig::default(), None).await;
    let task = path.request(1, 0x41);
    let frame = path.next_frame().await;
    path.client
        .configure_routed_path_max_npdu(&ROUTER, DNET, 128)
        .unwrap();
    path.reject().await;
    sleep(Duration::from_millis(10)).await;
    assert_eq!(path.client.below_minimum_reject_drops(), 1);
    assert_eq!(
        path.client.routed_path_limits(),
        [listed(Some(128), None, false)]
    );
    path.ack(frame.invoke_id).await;
    assert!(task.await.unwrap().unwrap().is_empty());
    path.stop().await;
}

/// A clear while a request is in flight works as a configure does: the
/// request keeps its size, and the reject for it fails it but teaches the
/// cleared path nothing (it would have learned 314).
#[tokio::test(start_paused = true)]
async fn a_clear_while_a_request_is_in_flight_learns_nothing_from_its_reject() {
    let mut path = Path::new(ClientConfig::default(), Some(1497)).await;
    let task = path.request(LARGE, 0x41);
    let frame = path.next_frame().await;
    assert!(!frame.segmented);
    path.client.clear_routed_path_limit(&ROUTER, DNET).unwrap();
    path.reject().await;
    assert!(too_long(task.await.unwrap()));
    assert!(path.client.routed_path_limits().is_empty());
    path.stop().await;
}

/// A below-minimum reject for a request sized before a clear is counted,
/// but doesn't mark the path just put back on the default.
#[tokio::test(start_paused = true)]
async fn a_below_minimum_reject_sized_before_a_clear_leaves_no_mark() {
    let mut path = Path::new(ClientConfig::default(), Some(1497)).await;
    let task = path.request(1, 0x41);
    let frame = path.next_frame().await;
    path.client.clear_routed_path_limit(&ROUTER, DNET).unwrap();
    path.reject().await;
    sleep(Duration::from_millis(10)).await;
    assert_eq!(path.client.below_minimum_reject_drops(), 1);
    assert!(path.client.routed_path_limits().is_empty());
    path.ack(frame.invoke_id).await;
    assert!(task.await.unwrap().unwrap().is_empty());
    path.stop().await;
}

/// A reason 4 that comes between two requests finds none active on the
/// path: it is discarded, uncounted, and neither a limit just set nor a
/// learned one moves. The next request goes out at once at the new limit.
#[tokio::test(start_paused = true)]
async fn a_reject_between_two_requests_after_a_change_is_discarded() {
    let mut path = Path::at(DEFAULTS, None).await;
    path.unanswered(DEFAULTS, 1).await;
    path.client
        .configure_routed_path_max_npdu(&ROUTER, DNET, 480)
        .unwrap();
    path.reject().await;
    sleep(Duration::from_millis(10)).await;
    assert_eq!(
        (
            path.client.below_minimum_reject_drops(),
            path.client.too_long_reject_drops()
        ),
        (0, 0)
    );
    assert_eq!(
        path.client.routed_path_limits(),
        [listed(Some(480), None, false)]
    );
    let first = path.next_goes_out_after(LARGE, Duration::ZERO, 469).await;
    assert!(!first.segmented);
    path.stop().await;
}

/// A clear checks for the path's entry and clears it under one lock, so a
/// request to a new path reclaiming that entry on a full table never makes
/// the clear fail for capacity (#2667). One task keeps taking new paths
/// through a one-entry table while another recreates the path and clears
/// it. The one-lock shape is what makes the race impossible; this test only
/// guards against a return to a check and a reservation in two steps, and
/// catches that in some runs, not every one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clear_racing_a_reclaim_never_reports_capacity() {
    let limits = Arc::new(RoutedPathLimits::with_capacity(
        1,
        StdDuration::from_millis(1),
        1,
    ));
    let churn = {
        let limits = Arc::clone(&limits);
        tokio::spawn(async move {
            for round in 0..2_000u16 {
                // A path the clear never names; busy only for a moment.
                if let Ok(lease) = limits.acquire(&[9], 1 + round % 100).await {
                    drop(lease);
                }
                tokio::task::yield_now().await;
            }
        })
    };
    for _ in 0..2_000 {
        if let Ok(lease) = limits.acquire(&ROUTER, DNET).await {
            drop(lease);
        }
        match limits.clear(&ROUTER, DNET) {
            Ok(()) => {}
            Err(Error::RoutedPathCapacityExceeded { .. }) => {
                panic!("a clear reported capacity for a path it had nothing to clear on")
            }
            Err(other) => panic!("{other:?}"),
        }
        tokio::task::yield_now().await;
    }
    churn.await.unwrap();
}
