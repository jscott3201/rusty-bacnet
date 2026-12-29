//! A wait that is dropped costs the others no place (#2202, #3237): globally,
//! per network and under an overlay, before its place has come and after;
//! the meter doesn't count it.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Waker};

use super::tests::at;
use super::*;

/// A wait polled once, so it is in line.
type Wait<'a, T = ()> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// Poll `wait` once and check it is waiting for its place.
fn waiting<T>(mut wait: Wait<'_, T>) -> Wait<'_, T> {
    let polled = wait.as_mut().poll(&mut Context::from_waker(Waker::noop()));
    assert!(polled.is_pending(), "its place is still to come");
    wait
}

/// `count` waits under the global cap alone, each in line.
fn global_waits(limits: &RequestLimits, count: usize) -> Vec<Wait<'_>> {
    (0..count)
        .map(|_| waiting(Box::pin(async { limits.without_turn(None).await.unwrap() })))
        .collect()
}

/// `count` waits for turns at distinct devices on `network`, each in line.
fn network_waits(limits: &RequestLimits, network: u16, count: u32) -> Vec<Wait<'_>> {
    (0..count)
        .map(|device| {
            waiting(Box::pin(async move {
                drop(limits.turn(&at(network, device)).await.unwrap())
            }))
        })
        .collect()
}

/// How long one more request under the global cap waits from now.
async fn next_global(limits: &RequestLimits) -> Duration {
    let start = Instant::now();
    limits.without_turn(None).await.unwrap();
    Instant::now() - start
}

/// How long one more request to `network` waits from now.
async fn next_on(limits: &RequestLimits, network: u16) -> Duration {
    let start = Instant::now();
    drop(limits.turn(&at(network, 99)).await.unwrap());
    Instant::now() - start
}

/// Five waits dropped, in any order, leave nothing behind: the next request
/// goes at the first place after the one that went.
#[tokio::test(start_paused = true)]
async fn dropped_waits_cost_no_place() {
    let limits = RequestLimits::new(10);
    limits.without_turn(None).await.unwrap();
    let mut waits: Vec<Option<Wait<'_>>> = global_waits(&limits, 5).into_iter().map(Some).collect();
    for i in [2, 0, 4, 1, 3] {
        drop(waits[i].take());
    }
    assert_eq!(next_global(&limits).await, Duration::from_millis(100));
    assert_eq!(next_global(&limits).await, Duration::from_millis(100));
}

/// `count` waits under the global cap, each in line and polled by a task of
/// its own, with when they went since `start`.
async fn live_waits(
    limits: &Arc<RequestLimits>,
    start: Instant,
    count: usize,
) -> Vec<tokio::task::JoinHandle<Duration>> {
    let mut waits = Vec::new();
    for _ in 0..count {
        let limits = Arc::clone(limits);
        waits.push(tokio::spawn(async move {
            limits.without_turn(None).await.unwrap();
            Instant::now() - start
        }));
        tokio::task::yield_now().await;
    }
    waits
}

/// A wait dropped between live ones moves those after it up, and a request
/// that comes later goes behind them: no place stays empty.
#[tokio::test(start_paused = true)]
async fn live_waits_move_up_as_one_before_them_is_dropped() {
    let limits = Arc::new(RequestLimits::new(10));
    let start = Instant::now();
    limits.without_turn(None).await.unwrap();
    let mut waits = live_waits(&limits, start, 3).await;
    waits.remove(0).abort();
    tokio::task::yield_now().await;
    assert_eq!(next_global(&limits).await, Duration::from_millis(300));
    for (wait, went) in waits.into_iter().zip([100, 200]) {
        assert_eq!(wait.await.unwrap(), Duration::from_millis(went));
    }
}

/// The same for a network's rate: with the waits for it dropped, the next
/// request there goes within one of its intervals.
#[tokio::test(start_paused = true)]
async fn dropped_waits_cost_no_place_on_their_network() {
    let limits = RequestLimits::new(0).with_network_rates(20, [(2001, 2)]);
    drop(limits.turn(&at(2001, 50)).await.unwrap());
    drop(network_waits(&limits, 2001, 4));
    assert_eq!(next_on(&limits, 2001).await, Duration::from_millis(500));
}

/// Under an overlay, per network and globally; and once that is switched off
/// its slower spacing leaves nothing behind for the limits' own requests: the
/// next one is spaced from the last that went as the limits say.
#[tokio::test(start_paused = true)]
async fn dropped_waits_under_an_overlay_cost_no_place() {
    let limits = RequestLimits::new(50);
    let overlay = Overlay {
        global: 0,
        network: 0,
        rates: vec![(2001, 1)],
    };
    limits.set_overlay(Some(&overlay));
    drop(limits.turn(&at(2001, 50)).await.unwrap());
    drop(network_waits(&limits, 2001, 3));
    assert_eq!(next_on(&limits, 2001).await, Duration::from_secs(1));

    limits.set_overlay(Some(&Overlay {
        global: 2,
        ..overlay
    }));
    tokio::time::sleep(Duration::from_secs(2)).await;
    limits.without_turn(None).await.unwrap();
    let waits = global_waits(&limits, 4);
    limits.set_overlay(None);
    drop(waits);
    assert_eq!(
        next_global(&limits).await,
        Duration::from_millis(20),
        "after the one request that went, as the limits space them"
    );
}

/// A wait dropped after its place has come, which it didn't take, leaves
/// that to the next request.
#[tokio::test(start_paused = true)]
async fn a_wait_dropped_as_its_place_has_come_leaves_it_to_the_next() {
    let limits = RequestLimits::new(10);
    limits.without_turn(None).await.unwrap();
    let wait = waiting(Box::pin(limits.without_turn(None)));
    tokio::time::advance(Duration::from_millis(150)).await;
    drop(wait);
    assert_eq!(next_global(&limits).await, Duration::ZERO);
}

/// The meter counts the requests that went, not the waits dropped.
#[tokio::test(start_paused = true)]
async fn the_meter_leaves_out_dropped_waits() {
    let limits = RequestLimits::new(10);
    limits.without_turn(None).await.unwrap();
    drop(global_waits(&limits, 3));
    limits.without_turn(None).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(limits.recent(), 2);
}

/// A charged request whose token came at once, withdrawn while it waits
/// for its device's gate or for a place, gives the token back: the
/// bucket's next take goes at once.
#[tokio::test(start_paused = true)]
async fn a_request_withdrawn_after_its_token_gives_it_back() {
    let fresh = || {
        let bucket = Arc::new(TokenBucket::new(1, 1));
        (Arc::clone(&bucket), Arc::new(Account::new(Some(bucket))))
    };
    let at_once = |bucket: &TokenBucket| {
        let mut take = std::pin::pin!(bucket.take());
        take.as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_ready()
    };

    let limits = RequestLimits::new(0);
    let (bucket, account) = fresh();
    let busy = limits.turn(&at(0, 1)).await.unwrap();
    let wait = waiting(Box::pin(charged(Arc::clone(&account), async {
        drop(limits.turn(&at(0, 1)).await.unwrap());
    })));
    drop(wait);
    drop(busy);
    assert!(at_once(&bucket), "given back while waiting for the gate");

    let limits = RequestLimits::new(1);
    let (bucket, account) = fresh();
    limits.without_turn(None).await.unwrap();
    let wait = waiting(Box::pin(charged(account, async {
        limits.without_turn(None).await.unwrap();
    })));
    drop(wait);
    assert!(at_once(&bucket), "given back while waiting for a place");
}

/// Waiting until a request could go waits for those in line before it, and
/// not for one that was dropped.
#[tokio::test(start_paused = true)]
async fn waiting_until_free_counts_no_dropped_wait() {
    let limits = Arc::new(RequestLimits::new(10));
    let start = Instant::now();
    limits.without_turn(None).await.unwrap();
    let waits = live_waits(&limits, start, 3).await;
    waits[1].abort();
    tokio::task::yield_now().await;
    limits.wait_free().await;
    assert_eq!(start.elapsed(), Duration::from_millis(300));
    for (wait, went) in waits.into_iter().zip([Some(100), None, Some(200)]) {
        assert_eq!(wait.await.ok(), went.map(Duration::from_millis));
    }
}
