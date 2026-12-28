//! The question which instance a device is (#2833), asked of one behind a
//! router beside others there, where it takes its turn on the path as every
//! request of the hub's does (#3188). On paused time.

use std::time::Duration;

use bacnet_types::request_settings::RequestSettings;
use tokio::time::Instant;

use super::hub::{Lease, Phase, WatchOptions};
use super::name_refusal_tests::{EVERY, HOUR, LATE, REQUESTS, waits_for_its_name};
use super::options::Reads;
use super::test_site::{Sent, Site, point, station};
use super::{Binding, Point};
use crate::device::test_bus::failure::Failure;
use crate::limits::RequestLimits;

/// Devices behind one router, polled each `every`.
async fn site(devices: u8, every: Duration, (timeout, retries): (u64, u8)) -> Site {
    let options = WatchOptions {
        subscribe: false,
        reads: Reads::value(),
        poll_every: every,
        ..WatchOptions::default()
    };
    let requests = RequestSettings::new()
        .with_apdu_timeout(Duration::from_secs(timeout))
        .with_apdu_retries(retries);
    Site::start(devices, options, requests, RequestLimits::new(0)).await
}

/// AI 1 of device `n`, by its instance.
fn following(n: u8) -> Point {
    Point {
        device: Binding::Follows {
            instance: 2000 + u32::from(n),
            network: None,
        },
        ..point(n, 1)
    }
}

fn is_live(lease: &Lease) -> bool {
    lease.snapshot().state == Phase::Live
}

/// When device 1 left a request unanswered at or after `from`, and any
/// other device.
fn lost(site: &Site, from: Instant) -> (Vec<Instant>, Vec<Instant>) {
    let sent = site.sent(from).into_iter().filter(|sent| sent.lost);
    let (first, others): (Vec<Sent>, Vec<Sent>) = sent.partition(|sent| sent.to == 1);
    let at = |sent: Vec<Sent>| sent.into_iter().map(|sent| sent.at).collect();
    (at(first), at(others))
}

/// A device short of resources answers the question with an abort, while
/// three others are silent. That is an answer, so the question doesn't wait
/// as theirs do: each time its wait is over it is the next request on the
/// path. Once the device says its name the point starts.
#[tokio::test(start_paused = true)]
async fn a_question_answered_without_a_name_is_next_when_it_is_due() {
    for requests in REQUESTS {
        let site = site(4, EVERY, requests).await;
        (2..=4).for_each(|n| site.device(n, |device| device.silent = true));
        let gone: Vec<Lease> = (2..=4).map(|n| site.lease(n, 1)).collect();
        tokio::time::sleep(HOUR / 4).await;
        site.device(1, |device| device.unnamed.alone = Some(Failure::BUSY));
        // The client may have forgotten it by now.
        site.announce(1).await;
        tokio::time::sleep(LATE).await;
        let from = Instant::now();
        let lease = site.hub.watch(following(1)).unwrap();
        tokio::time::sleep(HOUR / 2).await;
        assert!(waits_for_its_name(&lease), "{requests:?}");
        let asked = {
            let devices = site.devices.lock().unwrap();
            devices.by[&1].unnamed.asked(from).0
        };
        assert!(asked.len() >= 7, "{requests:?}: {asked:?}");
        let mut wait = EVERY;
        for two in asked.windows(2) {
            let due = two[0] + wait;
            assert!(two[1] >= due - LATE, "{requests:?}: {asked:?}");
            let sent = site.sent(due + LATE);
            let before = sent.iter().filter(|sent| sent.at < two[1]).count();
            assert_eq!(before, 0, "{requests:?}: {wait:?} after {:?}", two[0]);
            wait *= 2;
        }
        site.device(1, |device| device.unnamed.alone = None);
        tokio::time::sleep(HOUR).await;
        assert!(is_live(&lease), "{requests:?}: {:?}", lease.snapshot());
        assert!(!gone.iter().any(is_live));
        drop((lease, gone));
        site.stop().await;
    }
}

/// A device that never answers the question, polled beside two that answer
/// and one that is silent. As its point starts the question goes with one
/// attempt in each turn, and others go between. After that it is asked once
/// an hour, as what is known not to answer: never before three times as long
/// after the last such ask as that took. It is live all the while, and no
/// value of the others gets older than an interval and that ask.
#[tokio::test(start_paused = true)]
async fn a_question_never_answered_goes_as_any_silent_ask() {
    for requests in REQUESTS {
        let one = Duration::from_secs(requests.0);
        let budget = one * (u32::from(requests.1) + 1);
        let site = site(4, EVERY, requests).await;
        site.device(1, |device| device.loses.wildcard = true);
        let mut others: Vec<Lease> = (2..=4).map(|n| site.lease(n, 1)).collect();
        tokio::time::sleep(EVERY).await;
        site.device(4, |device| device.silent = true);
        let gone = others.pop();
        let from = Instant::now();
        let lease = site.hub.watch(following(1)).unwrap();
        while !is_live(&lease) {
            assert!(from.elapsed() <= 4 * EVERY * 4, "{requests:?}");
            tokio::time::sleep(LATE / 2).await;
        }
        let (asked, _) = lost(&site, from);
        assert_eq!(asked.len(), usize::from(requests.1) + 1, "{requests:?}");
        for two in asked.windows(2) {
            let sent = site.sent(two[0]);
            let between = sent.iter().filter(|sent| sent.to > 1 && sent.at < two[1]);
            assert!(between.count() > 0, "{requests:?}: {asked:?}");
        }

        // The hub asks once more after the first poll.
        tokio::time::sleep(HOUR / 12).await;
        for hour in 1..=5 {
            let from = Instant::now();
            while from.elapsed() < HOUR {
                assert!(is_live(&lease), "{requests:?}: {:?}", lease.snapshot());
                for other in &others {
                    let age = other.snapshot().updated.unwrap().elapsed();
                    // Each fourth ask of the silent device takes a budget.
                    let most = EVERY + budget + LATE;
                    assert!(age <= most, "{requests:?}, hour {hour}: {age:?}");
                }
                tokio::time::sleep(LATE).await;
            }
            let (asked, silent) = lost(&site, from);
            assert!((1..=2).contains(&asked.len()), "{requests:?}: {asked:?}");
            let before = silent.iter().rfind(|at| **at < asked[0]);
            let apart = before.map(|before| asked[0] - *before);
            assert!(
                apart.is_none_or(|a| a >= 4 * one),
                "{requests:?}: {apart:?}"
            );
        }
        drop((lease, others, gone));
        site.stop().await;
    }
}

/// The question a device never answers, due for the longer ask of every
/// fourth, while units follow each other without a pause to another device:
/// it doesn't go between two of them, so no unit waits for longer than one
/// attempt, and goes once they pause. The point stays live.
#[tokio::test(start_paused = true)]
async fn no_unit_waits_for_a_longer_question() {
    for requests in REQUESTS {
        let one = Duration::from_secs(requests.0);
        let attempts = usize::from(requests.1) + 1;
        let site = site(2, HOUR / 12, requests).await;
        site.device(1, |device| device.loses.wildcard = true);
        site.device(2, |device| device.late = LATE / 2);
        let from = Instant::now();
        let lease = site.hub.watch(following(1)).unwrap();
        // The start's and once more after the first poll, and then once in
        // each of three hours.
        while lost(&site, from).0.len() < attempts + 4 {
            tokio::time::sleep(EVERY).await;
        }
        tokio::time::sleep(HOUR - 2 * EVERY).await;
        let from = Instant::now();
        let mut longest = Duration::ZERO;
        while from.elapsed() < HOUR / 6 {
            let (limits, device) = (site.client.limits(), station(2));
            let asked = Instant::now();
            let unit = async {
                let turn = limits.turn(&device).await.unwrap();
                longest = longest.max(asked.elapsed());
                tokio::time::sleep(LATE / 2).await;
                drop(turn);
            };
            limits.together(&device, 10 * EVERY, unit).await;
            assert!(is_live(&lease), "{requests:?}: {:?}", lease.snapshot());
        }
        assert!(longest <= one, "{requests:?}: {longest:?}");
        let meanwhile = lost(&site, from).0.len();
        assert_eq!(meanwhile, usize::from(attempts == 1), "{requests:?}");
        tokio::time::sleep(HOUR / 6).await;
        assert_eq!(lost(&site, from).0.len(), attempts, "{requests:?}");
        assert!(is_live(&lease), "{requests:?}: {:?}", lease.snapshot());
        drop(lease);
        site.stop().await;
    }
}
