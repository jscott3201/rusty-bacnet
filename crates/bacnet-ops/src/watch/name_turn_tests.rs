//! The question which instance a device is (#2833), asked of one behind a
//! router beside others there, where it takes its turn on the path as every
//! request of the hub's does (#3188). On paused time.

use std::time::Duration;

use bacnet_types::request_settings::RequestSettings;
use tokio::time::Instant;

use super::hub::{Lease, Phase, WatchOptions};
use super::name_refusal_tests::{
    EVERY, HOUR, LATE, REQUESTS, following as follows_lab, polling, start_at, waits_for_its_name,
};
use super::options::Reads;
use super::test_cases::by_case;
use super::test_lab::Place;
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
/// path, or the one after one of theirs. Once the device says its name the
/// point starts.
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
            let mut before = site.sent(due + LATE);
            before.retain(|sent| sent.at < two[1]);
            let one = before.windows(2).all(|two| two[0].to == two[1].to);
            assert!(one, "{requests:?}: {before:?} {wait:?} after {:?}", two[0]);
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
/// attempt, and once more alone after the first wait. After that it is asked
/// once an hour, as what is known not to answer: never before three times as
/// long after the last such ask as that took. It is live all the while, and
/// no value of the others gets older than an interval and that ask.
async fn a_question_never_answered_goes_as_any_silent_ask(requests: (u64, u8)) {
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
        assert!(from.elapsed() <= 4 * EVERY, "{requests:?}");
        tokio::time::sleep(LATE / 2).await;
    }
    assert_eq!(lost(&site, from).0.len(), 1, "{requests:?}");
    // The one after the first wait, and maybe the probe after that.
    tokio::time::sleep(HOUR / 12).await;
    let asked = lost(&site, from).0.len();
    assert!((2..=3).contains(&asked), "{requests:?}: {asked}");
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

by_case!(a_question_never_answered_goes_as_any_silent_ask in REQUESTS: three_seconds, defaults);

/// The question a device never answers, due for the longer ask of every
/// fourth, while units follow each other without a pause to another device:
/// it goes with one attempt between two of them, so no unit waits for longer,
/// and the longer one an hour later, as they pause. The point stays live.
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
        // The start's and once more after the first wait, and then once in
        // each of two hours: the next would have every attempt.
        while lost(&site, from).0.len() < 4 {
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
        assert_eq!(lost(&site, from).0.len(), 1, "{requests:?}");
        tokio::time::sleep(HOUR).await;
        assert_eq!(lost(&site, from).0.len(), 1 + attempts, "{requests:?}");
        assert!(is_live(&lease), "{requests:?}: {:?}", lease.snapshot());
        drop(lease);
        site.stop().await;
    }
}

/// A device that ignores the question is watched beside others that answer,
/// more of them and slower ones, without and with subscriptions. The start
/// asks it once, so its first value is there a timeout after it was read,
/// each request having waited for the others' polls once, and its other points
/// follow within a second timeout. If they are only polled the question rides
/// with their first reads, and is lost with them once before that; and the
/// point that the probe read goes first then.
#[tokio::test(start_paused = true)]
async fn an_ignored_question_holds_the_first_value_back_by_one_timeout() {
    let beside = [(1, 0), (5, 200), (10, 500), (20, 500)];
    for ((others, late), subscribe) in beside.into_iter().flat_map(|b| [(b, false), (b, true)]) {
        for requests in REQUESTS {
            let what = format!("{requests:?}, {others} of {late} ms, subscribe {subscribe}");
            let (one, late) = (Duration::from_secs(requests.0), Duration::from_millis(late));
            let options = WatchOptions {
                subscribe,
                reads: Reads::value(),
                ..WatchOptions::default()
            };
            let settings = RequestSettings::new()
                .with_apdu_timeout(one)
                .with_apdu_retries(requests.1);
            let site = Site::start(others + 1, options, settings, RequestLimits::new(0)).await;
            for n in 2..=others + 1 {
                site.device(n, |device| {
                    (device.refuses_cov, device.late) = (true, late);
                });
            }
            let healthy: Vec<Lease> = (2..=others + 1).map(|n| site.lease(n, 1)).collect();
            tokio::time::sleep(EVERY * 3).await;
            site.device(1, |device| device.loses.wildcard = true);
            let from = Instant::now();
            let points = (1..=4).map(|input| Point {
                object: point(1, input).object,
                ..following(1)
            });
            let leases: Vec<Lease> = points.map(|p| site.hub.watch(p).unwrap()).collect();
            let has_value = |lease: &Lease| lease.snapshot().updated.is_some();
            // What the others' polls take, one after another.
            let round = late * u32::from(others);
            // Every attempt of the request with their first reads, the wait
            // after the first of them, the probe, and the point that goes
            // first.
            let together = match subscribe {
                true => Duration::ZERO,
                false => (one + round) * (u32::from(requests.1) + 2) + 3 * one + 2 * round,
            };
            let second = Duration::from_secs(1);
            while !has_value(&leases[0]) {
                let most = together + one + 2 * round + second;
                assert!(from.elapsed() <= most, "{what}");
                tokio::time::sleep(LATE / 2).await;
            }
            while !leases.iter().all(has_value) {
                let most = together + 2 * one + 8 * round + second;
                assert!(from.elapsed() <= most, "{what}");
                tokio::time::sleep(LATE / 2).await;
            }
            drop((leases, healthy));
            site.stop().await;
        }
    }
}

/// A healthy device loses its answer to the question of a start. Its point
/// runs without a name, and it is asked once more after the first wait, also
/// if the next poll comes much later: then it is named, and not an hour
/// later.
#[tokio::test(start_paused = true)]
async fn one_lost_answer_doesnt_cost_a_device_its_name() {
    for (requests, every) in REQUESTS
        .into_iter()
        .flat_map(|r| [(r, EVERY), (r, HOUR / 12)])
    {
        let what = format!("{requests:?}, polled each {every:?}");
        let site = site(2, every, requests).await;
        site.device(1, |device| device.loses.wildcard = true);
        let from = Instant::now();
        let lease = site.hub.watch(following(1)).unwrap();
        while !is_live(&lease) {
            assert!(from.elapsed() <= EVERY, "{what}");
            tokio::time::sleep(LATE / 2).await;
        }
        assert_eq!(site.client.said(&station(1)), None, "{what}");
        site.device(1, |device| device.loses.wildcard = false);
        let first = site.hub.options().poll_backoff.first;
        tokio::time::sleep(first + EVERY + LATE).await;
        assert_eq!(site.client.said(&station(1)), Some(2001), "{what}");
        assert_eq!(lost(&site, from).0.len(), 1, "{what}");
        assert!(is_live(&lease), "{what}: {:?}", lease.snapshot());
        drop(lease);
        site.stop().await;
    }
}

/// On the local network a start asks the question as often as the client's
/// settings allow. Left unanswered so, it isn't asked again until the first
/// poll is over.
#[tokio::test(start_paused = true)]
async fn a_local_start_asks_with_every_attempt() {
    for (timeout, retries) in REQUESTS {
        let options = WatchOptions {
            poll_every: HOUR / 12,
            ..polling()
        };
        let lab = start_at(options, ((timeout, retries), Place::Local)).await;
        lab.silent(|silent| silent.wildcard = true);
        let from = Instant::now();
        let lease = lab.hub.watch(follows_lab(1)).unwrap();
        tokio::time::sleep(HOUR / 15).await;
        assert!(is_live(&lease), "{:?}", lease.snapshot());
        assert_eq!(lab.lost(from).len(), usize::from(retries) + 1);
        tokio::time::sleep(HOUR / 12).await;
        assert!(lab.lost(from).len() > usize::from(retries) + 1);
        drop(lease);
        lab.stop().await;
    }
}
