//! How long a place waits for a request that is polled late, and what one
//! that is polled seldom, or never again, costs the others (#3270). The
//! clock is paused, so every instant is exact.

use std::pin::Pin;
use std::task::{Context, Waker};

use tokio::task::JoinSet;

use super::tests::at;
use super::unit_tests::{Log, SECOND, ask, ms};
use super::*;

type Wait = Pin<Box<dyn Future<Output = ()> + Send>>;

/// A request of `name` to `device`, answered at once, as a wait.
fn waits(limits: &Arc<RequestLimits>, log: &Log, device: DeviceAddress, name: &str) -> Wait {
    let (limits, log, name) = (Arc::clone(limits), log.clone(), name.to_string());
    Box::pin(async move { ask(&limits, &log, &device, name, ms(0)).await.unwrap() })
}

/// `wait`, polled once. Whether it is over.
fn polled(wait: &mut Wait) -> bool {
    let once = wait.as_mut().poll(&mut Context::from_waker(Waker::noop()));
    once.is_ready()
}

/// A reader of `device` without a pause, each read answered in 50 ms.
fn reader(limits: &Arc<RequestLimits>, log: &Log, device: DeviceAddress) {
    let (limits, log) = (Arc::clone(limits), log.clone());
    tokio::spawn(async move {
        loop {
            ask(&limits, &log, &device, "read", ms(50)).await.unwrap();
        }
    });
}

/// A request that is polled every 200 ms goes while 40 readers fill the
/// rate, soon after its turn has come.
#[tokio::test(start_paused = true)]
async fn a_request_polled_now_and_then_goes() {
    // From where on it is polled, within a place's time.
    for offset in (0..100).step_by(10) {
        let (limits, log) = (Arc::new(RequestLimits::new(10)), Log::new());
        for device in 1..=40 {
            reader(&limits, &log, at(0, device));
        }
        tokio::time::sleep(10 * SECOND + ms(offset)).await;
        let from = log.elapsed();
        let mut wait = waits(&limits, &log, at(0, 100), "seldom");
        while !polled(&mut wait) {
            assert!(log.elapsed() - from < 6 * SECOND, "{offset}");
            tokio::time::sleep(ms(200)).await;
        }
        // A round of the others takes 4 s.
        assert!(log.elapsed() - from > 3 * SECOND, "{offset}: its turn");
    }
}

/// One that is polled every 10 s, and one that nobody polls again, cost the
/// others 1.6 s at the most in all; the first goes as it is polled while a
/// place is free.
#[tokio::test(start_paused = true)]
async fn a_request_polled_seldom_costs_the_others_little() {
    for polled_again in [true, false] {
        let (limits, log) = (Arc::new(RequestLimits::new(10)), Log::new());
        for device in 1..=40 {
            reader(&limits, &log, at(0, device));
        }
        tokio::time::sleep(SECOND).await;
        let mut wait = waits(&limits, &log, at(0, 100), "seldom");
        assert!(!polled(&mut wait));
        for _ in 0..30 {
            tokio::time::sleep(10 * SECOND).await;
            if polled_again && log.when("seldom").is_empty() {
                let _ = polled(&mut wait);
            }
        }
        let places = log.elapsed().as_millis() / 100 + 1;
        let lost = places - log.names().len() as u128;
        assert!(lost <= 16, "{polled_again}: {lost} places");
        if !polled_again {
            assert!(lost <= 1, "it was passed over once: {lost} places");
        }
    }
}

/// An application polls several requests by hand, makes one after another
/// of its own and leaves the others waiting: `left` requests nobody polls.
/// Each has its 50 ms, but they have them side by side, so the own ones wait
/// that long once and not for each. Behind a router, and at a rate.
#[tokio::test(start_paused = true)]
async fn a_caller_waits_once_for_all_the_requests_it_left() {
    for (rate, network) in [(0, 5), (10, 5), (10, 0)] {
        for left in [0, 1, 3, 16, 32] {
            let (limits, log) = (Arc::new(RequestLimits::new(rate)), Log::new());
            let out = {
                let (limits, log) = (Arc::clone(&limits), log.clone());
                async move { ask(&limits, &log, &at(network, 200), "out", SECOND).await }
            };
            tokio::spawn(out);
            tokio::task::yield_now().await;
            let _left: Vec<_> = (1..=left)
                .map(|device| {
                    let mut wait = waits(&limits, &log, at(network, device), "left");
                    assert!(!polled(&mut wait));
                    wait
                })
                .collect();
            for device in 100..110 {
                waits(&limits, &log, at(network, device), "own").await;
            }
            let own = log.when("own");
            // Behind the router they wait for the one that is out.
            let first = if network == 0 { 100 } else { 1_000 };
            let once = if left == 0 { 0 } else { 50 };
            let spacing = if rate == 0 { 0 } else { 100 };
            let expected: Vec<_> = (0..10).map(|i| first + once + i * spacing).collect();
            assert_eq!(own, expected, "{rate} {network} {left}");
        }
    }
}

/// The same where all that are left are polled again between two own ones,
/// as by a stream that is asked for its next item now and then: the time a
/// place waits for them doubles each time, side by side as before, so all
/// own ones together wait 1.6 s at the most.
#[tokio::test(start_paused = true)]
async fn a_stream_polled_between_own_requests_costs_as_much_as_one() {
    for (rate, network) in [(0, 5), (10, 5), (10, 0)] {
        for left in [1, 3, 16] {
            let (limits, log) = (Arc::new(RequestLimits::new(rate)), Log::new());
            let out = {
                let (limits, log) = (Arc::clone(&limits), log.clone());
                async move { ask(&limits, &log, &at(network, 200), "out", SECOND).await }
            };
            tokio::spawn(out);
            tokio::task::yield_now().await;
            let mut all: Vec<_> = (1..=left)
                .map(|device| waits(&limits, &log, at(network, device), "left"))
                .collect();
            for device in 100..150 {
                all.retain_mut(|wait| !polled(wait));
                waits(&limits, &log, at(network, device), "own").await;
            }
            let own = log.when("own");
            let last = own[49];
            let spacing = if rate == 0 { 0 } else { 100 };
            // Those left that went had a place each.
            let gone = log.when("left").len() as u128;
            let least = 1_000 + (49 + gone) * spacing;
            assert!(
                last <= least + 1_600,
                "{rate} {network} {left}: {last}, {least}"
            );
        }
    }
}

/// Twenty that wait and are polled only every 10 s, at once, cost the others
/// no more than one: a place waits for all of them side by side.
#[tokio::test(start_paused = true)]
async fn several_requests_polled_seldom_wait_side_by_side() {
    let (limits, log) = (Arc::new(RequestLimits::new(10)), Log::new());
    for device in 1..=40 {
        reader(&limits, &log, at(0, device));
    }
    tokio::time::sleep(SECOND).await;
    let mut seldom = JoinSet::new();
    for device in 100..120 {
        let mut wait = waits(&limits, &log, at(0, device), "seldom");
        seldom.spawn(async move {
            while !polled(&mut wait) {
                tokio::time::sleep(10 * SECOND).await;
            }
        });
    }
    tokio::time::sleep(300 * SECOND).await;
    let places = log.elapsed().as_millis() / 100 + 1;
    let lost = places - log.names().len() as u128;
    assert!(lost <= 16, "{lost}");
}

/// Behind a router one was asked five times at the same moment as a quicker
/// one, as the first in line was late each time. No place waits for it any
/// more, but it is woken as its turn comes: it goes, though others have the
/// path without a pause.
#[tokio::test(start_paused = true)]
async fn one_that_others_were_quicker_than_is_still_woken() {
    let (limits, log) = (Arc::new(RequestLimits::new(0)), Log::new());
    let mut late = waits(&limits, &log, at(5, 99), "late");
    let mut slow = waits(&limits, &log, at(5, 100), "slow");
    for device in 1..=5 {
        let out = limits.turn(&at(5, 200)).await.unwrap();
        assert!(!polled(&mut late) && !polled(&mut slow));
        let mut own = waits(&limits, &log, at(5, 200 + device), "own");
        assert!(!polled(&mut own));
        drop(out);
        own.await;
    }
    assert_eq!(log.when("own").len(), 5);
    let out = limits.turn(&at(5, 200)).await.unwrap();
    let slow = tokio::spawn(slow);
    tokio::task::yield_now().await;
    for device in 1..=40 {
        reader(&limits, &log, at(5, device));
    }
    tokio::task::yield_now().await;
    drop(out);
    let gone = tokio::time::timeout(5 * SECOND, slow).await;
    gone.expect("it goes").unwrap();
}
