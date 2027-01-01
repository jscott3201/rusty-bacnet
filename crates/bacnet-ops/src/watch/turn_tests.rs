//! A watch behind a router, where each request of the hub waits for the
//! turn on the path (#3188): however long, such a wait is no silence, and
//! what a request that goes unanswered teaches is counted from when it went.

use std::time::Duration;

use bacnet_types::request_settings::RequestSettings;
use tokio::time::Instant;

use super::hub::{Backoff, Hub, Lease, Phase, WatchOptions};
use super::options::Reads;
use super::test_lab::{SUBSCRIBE_COV, ai};
use super::test_site::{Site, point, station};
use crate::DeviceAddress;
use crate::limits::{RequestLimits, Turn};

/// An APDU timeout and its retries.
const REQUESTS: [(u64, u8); 2] = [(6, 3), (3, 0)];

const EVERY: Duration = Duration::from_secs(10);

const MINUTE: Duration = Duration::from_secs(60);

const STEP: Duration = Duration::from_millis(500);

/// Longer than any request of the hub's may take, with all its attempts,
/// and than a cancel waits for its turn and its answer.
const LONG: Duration = Duration::from_secs(100);

async fn site(subscribe: bool, every: Duration, requests: (u64, u8)) -> Site {
    let options = WatchOptions {
        subscribe,
        reads: Reads::value(),
        poll_every: every,
        ..WatchOptions::default()
    };
    site_with(options, requests).await
}

async fn site_with(options: WatchOptions, (timeout, retries): (u64, u8)) -> Site {
    let requests = RequestSettings::new()
        .with_apdu_timeout(Duration::from_secs(timeout))
        .with_apdu_retries(retries);
    Site::start(2, options, requests, RequestLimits::new(0)).await
}

/// Another's request has the path to the devices' network.
async fn hold(site: &Site) -> Turn {
    site.client.limits().turn(&station(2)).await.unwrap()
}

/// Each lease is in one of `phases` for `run`.
async fn stay(leases: &[Lease], phases: &[Phase], run: Duration, what: &str) {
    let until = Instant::now() + run;
    while Instant::now() < until {
        for lease in leases {
            let snapshot = lease.snapshot();
            assert!(phases.contains(&snapshot.state), "{what}: {snapshot:?}");
        }
        tokio::time::sleep(STEP).await;
    }
}

/// The path is another's for so long, as the watch starts and again as it is
/// polled or checked: no point's state changes, nothing goes out meanwhile,
/// and all are read as the path is free. A cancel that waits there is no
/// silence either.
#[tokio::test(start_paused = true)]
async fn a_wait_for_the_path_is_no_silence() {
    for requests in REQUESTS {
        for subscribe in [false, true] {
            let what = format!("{requests:?}, subscribing {subscribe}");
            let site = site(subscribe, EVERY, requests).await;
            // None within this test.
            site.client.limits().renew_together();
            let turn = hold(&site).await;
            let from = Instant::now();
            let mut leases = site.watch(1, 10);
            stay(&leases, &[Phase::Starting], LONG, &what).await;
            assert_eq!(site.sent(from), [], "{what}");
            drop(turn);
            tokio::time::sleep(2 * STEP).await;
            stay(&leases, &[Phase::Live], 3 * EVERY, &what).await;

            let turn = hold(&site).await;
            let from = Instant::now();
            drop(leases.pop());
            stay(&leases, &[Phase::Live], LONG, &what).await;
            assert_eq!(site.sent(from), [], "{what}");
            drop(turn);
            stay(&leases, &[Phase::Live], 6 * EVERY, &what).await;
            for lease in &leases {
                let updated = lease.snapshot().updated.unwrap();
                assert!(subscribe || updated.elapsed() <= EVERY + STEP, "{what}");
            }
            let sent = site.sent(from);
            assert!(!sent.is_empty() || subscribe, "{what}");
            let subscribed = sent.iter().filter(|sent| sent.service == SUBSCRIBE_COV);
            assert_eq!(subscribed.count(), 0, "{what}");
            drop(leases);
            site.stop().await;
        }
    }
}

/// The path is another's for half of a poll interval as two points come to a
/// device that is polled, and never answers for the first. How long the next
/// start may take is what the first took once it went. So the second goes at
/// once, and not after the next poll because it wouldn't seem to fit before
/// that.
#[tokio::test(start_paused = true)]
async fn a_start_is_timed_from_when_it_went() {
    let every = Duration::from_secs(300);
    for requests in REQUESTS {
        let one = Duration::from_secs(requests.0);
        let site = site(false, every, requests).await;
        site.device(1, |device| device.loses.objects.push(ai(1)));
        let polled = site.lease(1, 3);
        tokio::time::sleep(STEP).await;
        assert_eq!(polled.snapshot().state, Phase::Live);
        let turn = hold(&site).await;
        let leases = [site.lease(1, 1), site.lease(1, 2)];
        tokio::time::sleep(every / 2).await;
        drop(turn);
        let from = Instant::now();
        while leases[1].snapshot().state != Phase::Live {
            tokio::time::sleep(STEP).await;
        }
        // The first's request, and then that point asked alone.
        let most = one * (u32::from(requests.1) + 2) + STEP;
        assert!(from.elapsed() <= most, "{requests:?}: {:?}", from.elapsed());
        drop((polled, leases));
        site.stop().await;
    }
}

/// An application's request goes before the hub's that already wait for the
/// path, though those came first, and the hub's after it: neither a poll nor
/// a start holds up an order for longer than the one that is out.
#[tokio::test(start_paused = true)]
async fn an_own_request_goes_before_the_hubs_that_wait() {
    for subscribe in [false, true] {
        let options = WatchOptions {
            subscribe,
            reads: Reads::value(),
            poll_every: EVERY,
            ..WatchOptions::default()
        };
        let site = Site::start(5, options, RequestSettings::new(), RequestLimits::new(0)).await;
        let late = Duration::from_secs(2);
        for n in 1..=4 {
            site.device(n, |device| device.late = late);
        }
        let from = Instant::now();
        let leases: Vec<_> = (1..=4).map(|n| site.lease(n, 1)).collect();
        // One of theirs is out, and the others wait.
        tokio::time::sleep(STEP).await;
        assert_eq!(site.sent(from).len(), 1, "{subscribe}");
        let turn = site.client.limits().turn(&station(5)).await.unwrap();
        assert_eq!(from.elapsed(), late, "{subscribe}");
        assert_eq!(site.sent(from).len(), 1, "{subscribe}");
        drop(turn);
        tokio::time::sleep(20 * late).await;
        stay(&leases, &[Phase::Live], EVERY, "after it").await;
        drop(leases);
        site.stop().await;
    }
}

/// An ask of a silent object that waits for the path nearly until the next
/// poll, each fourth with all the client's attempts among them, has as many
/// attempts as still fit before that poll as it goes, not as it was made: no
/// other value gets older than an interval and one APDU timeout. It is put
/// off for a minute first, to leave each poll its time, and then goes.
#[tokio::test(start_paused = true)]
async fn an_ask_that_waited_doesnt_hold_up_the_next_poll() {
    let every = Duration::from_secs(60);
    for requests in REQUESTS {
        let one = Duration::from_secs(requests.0);
        let site = site(false, every, requests).await;
        site.device(1, |device| {
            device.loses.objects.push(ai(1));
            device.late = 2 * STEP;
        });
        let leases = site.watch(1, 3);
        // The start of the others, and the object is known to be silent.
        tokio::time::sleep(2 * every).await;
        stay(&leases[1..], &[Phase::Live], STEP, "started").await;
        let from = Instant::now();
        let updated = || leases[1].snapshot().updated.unwrap();
        for _ in 0..20 {
            let (last, before) = (updated(), Instant::now());
            // Until the next poll is out: another's request goes after it
            // then, before the ask.
            while !site.sent(before).iter().any(|sent| !sent.lost) {
                assert!(last.elapsed() <= every + one, "{requests:?}");
                tokio::time::sleep(STEP / 5).await;
            }
            let turn = hold(&site).await;
            assert_ne!(updated(), last, "{requests:?}");
            tokio::time::sleep_until(updated() + every - 3 * STEP).await;
            drop(turn);
        }
        let sent = site.sent(from);
        let asked = sent.iter().filter(|sent| sent.lost).count();
        assert!(asked >= 4, "{requests:?}: {asked}");
        drop(leases);
        site.stop().await;
    }
}

/// Beside a silent device, a silent object is asked for between two polls of
/// its own device only if that is over before the second: whenever the wait
/// after the other's probe ends, no poll waits for that ask. One that found
/// no such time for a minute may hold a poll up.
#[tokio::test(start_paused = true)]
async fn an_ask_leaves_the_next_poll_its_time() {
    for requests in REQUESTS {
        let one = Duration::from_secs(requests.0);
        // Each is due again soon after its last, and waits for the path.
        let options = WatchOptions {
            subscribe: false,
            reads: Reads::value(),
            poll_backoff: Backoff {
                first: EVERY,
                longest: EVERY,
            },
            ..WatchOptions::default()
        };
        let site = site_with(options, requests).await;
        let leases = site.watch(1, 2);
        let gone = site.lease(2, 1);
        tokio::time::sleep(EVERY).await;
        site.device(2, |device| device.silent = true);
        site.device(1, |device| device.loses.objects.push(ai(1)));
        tokio::time::sleep(60 * EVERY).await;
        let (from, last) = (Instant::now(), 6 * EVERY);
        let before = site.sent(from - last).into_iter();
        let mut before = before.filter(|sent| sent.to == 1 && sent.lost);
        // The last ask before that, or one longer ago.
        let mut asked = before.next_back().map_or(from - last, |sent| sent.at);
        stay(&leases[1..], &[Phase::Live], 720 * EVERY, "beside it").await;
        let sent = site.sent(from);
        let own: Vec<_> = sent.iter().filter(|sent| sent.to == 1).collect();
        let count = own.iter().filter(|sent| sent.lost).count();
        assert!(count >= 60, "{requests:?}: {count}");
        for three in own.windows(3).filter(|three| three[1].lost) {
            let [last, ask, next] = three else {
                unreachable!("they are three")
            };
            let waited = ask.at.duration_since(asked) >= MINUTE;
            asked = ask.at;
            let late = next.at.saturating_duration_since(last.at + EVERY);
            let held_up = ask.at + one > last.at + EVERY && late > STEP;
            // One with more attempts may hold the poll up for a timeout.
            let more = last.lost || next.lost;
            assert!(waited || more || !held_up, "{requests:?}: {three:?}");
        }
        drop((leases, gone));
        site.stop().await;
    }
}

/// An ask that waits for the path between two polls far apart is put off as
/// a point is added, whose start goes first. It goes after that, and not
/// only after the next poll.
#[tokio::test(start_paused = true)]
async fn an_ask_put_off_goes_between_the_same_polls() {
    let every = Duration::from_secs(300);
    for requests in REQUESTS {
        let one = Duration::from_secs(requests.0);
        let site = site(false, every, requests).await;
        site.device(1, |device| {
            device.loses.objects.push(ai(1));
            device.late = 2 * STEP;
        });
        let mut leases = site.watch(1, 2);
        tokio::time::sleep(4 * every).await;
        let before = Instant::now();
        while !site.sent(before).iter().any(|sent| !sent.lost) {
            tokio::time::sleep(STEP / 5).await;
        }
        // The poll is out; the ask waits behind this one.
        let turn = hold(&site).await;
        tokio::time::sleep(STEP).await;
        let from = Instant::now();
        leases.push(site.lease(1, 3));
        tokio::time::sleep(STEP).await;
        drop(turn);
        tokio::time::sleep(4 * one).await;
        let lost: Vec<_> = site.sent(from).iter().map(|sent| sent.lost).collect();
        let ask = lost.iter().position(|lost| *lost);
        assert!(ask.is_some_and(|ask| ask > 0), "{requests:?}: {lost:?}");
        assert_eq!(leases[2].snapshot().state, Phase::Live, "{requests:?}");
        drop(leases);
        site.stop().await;
    }
}

/// A device that needs one and a half timeouts, polled by two hubs, so its
/// polls alone take more time than there is. Another device is silent. An
/// object that didn't answer for a while is found again all the same: its ask
/// is put off for each poll that comes due, but not for longer than a minute.
#[tokio::test(start_paused = true)]
async fn an_ask_goes_where_the_polls_leave_no_time() {
    let (requests, one) = ((6, 3), Duration::from_secs(6));
    let site = site(false, EVERY, requests).await;
    site.device(1, |device| device.late = one * 3 / 2);
    let options = WatchOptions {
        subscribe: false,
        reads: Reads::value(),
        ..WatchOptions::default()
    };
    let another = Hub::new(site.client.clone(), options).unwrap();
    let mut leases = site.watch(1, 2);
    leases.extend([1, 2].map(|input| another.watch(point(1, input)).unwrap()));
    let gone = site.lease(2, 1);
    tokio::time::sleep(6 * EVERY).await;
    stay(&leases, &[Phase::Live], EVERY, "started").await;
    site.device(2, |device| device.silent = true);
    site.device(1, |device| device.loses.objects.push(ai(1)));
    let silent = |lease: &Lease| lease.snapshot().state == Phase::Unreachable;
    let from = Instant::now();
    while !silent(&leases[0]) || !silent(&leases[2]) || !silent(&gone) {
        assert!(from.elapsed() <= 60 * EVERY);
        tokio::time::sleep(STEP).await;
    }
    let mut back = Duration::ZERO;
    for _ in 0..5 {
        site.device(1, |device| device.loses.objects.clear());
        let from = Instant::now();
        while silent(&leases[0]) || silent(&leases[2]) {
            assert!(from.elapsed() <= 60 * EVERY, "not back");
            tokio::time::sleep(STEP).await;
        }
        back += from.elapsed();
        site.device(1, |device| device.loses.objects.push(ai(1)));
        tokio::time::sleep(100 * EVERY).await;
        assert!(silent(&leases[0]) && silent(&leases[2]));
        stay(&leases[1..2], &[Phase::Live], EVERY, "beside it").await;
    }
    // Each ask has the two attempts that it needs, and not only a fourth.
    assert!(back <= 5 * 25 * EVERY, "{back:?} for five");
    drop((leases, gone));
    assert!(another.shutdown(LONG).await);
    drop(another);
    site.stop().await;
}

/// Fifty local devices, read one after another without a pause, use up the
/// rate. A request behind the router has its place there from when it first
/// waited for the path, not from when it got it. So the devices there are
/// polled as if each had the path to itself: whatever their number, no value
/// gets older than it does without the others.
#[tokio::test(start_paused = true)]
async fn a_busy_rate_doesnt_make_polls_behind_a_router_late() {
    let (local, rate) = (50, 10);
    for networks_rate in [0, rate] {
        for devices in [1, 5, 10, 20] {
            let what = format!("{devices} devices, their network's rate {networks_rate}");
            let options = WatchOptions {
                subscribe: false,
                reads: Reads::value(),
                poll_every: EVERY,
                ..WatchOptions::default()
            };
            let limits = RequestLimits::new(rate).with_network_rates(0, [(5, networks_rate)]);
            let site = Site::start(devices, options, RequestSettings::new(), limits).await;
            let readers: Vec<_> = (0..local)
                .map(|n| {
                    let client = site.client.clone();
                    let device = DeviceAddress::new(0, &[10, 0, 1, n, 0xBA, 0xC0]).unwrap();
                    tokio::spawn(async move {
                        loop {
                            let turn = client.limits().turn(&device).await.unwrap();
                            tokio::time::sleep(Duration::from_millis(20)).await;
                            drop(turn);
                        }
                    })
                })
                .collect();
            // Each place at the rate is taken 5 s before it comes.
            tokio::time::sleep(EVERY).await;
            let leases: Vec<_> = (1..=devices).map(|n| site.lease(n, 1)).collect();
            // Until each device's polls have a place that comes in time.
            tokio::time::sleep(3 * EVERY).await;
            let until = Instant::now() + 6 * EVERY;
            while Instant::now() < until {
                for lease in &leases {
                    let updated = lease.snapshot().updated.expect("a first value");
                    let old = updated.elapsed();
                    assert!(old <= EVERY + STEP, "{what}: {old:?}");
                }
                tokio::time::sleep(STEP).await;
            }
            for reader in readers {
                reader.abort();
                assert!(reader.await.unwrap_err().is_cancelled(), "{what}");
            }
            drop(leases);
            site.stop().await;
        }
    }
}
