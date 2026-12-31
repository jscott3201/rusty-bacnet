//! The way to a device behind a router (#3188): the client forgets it 10
//! minutes after the device's last word, and learns another when the device
//! announces itself through another router. Neither changes the state of a
//! device that answers, and each request goes the way last known.

use std::sync::Arc;
use std::time::Duration;

use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::request_settings::RequestSettings;
use tokio::time::Instant;

use super::hub::{Lease, Lifetime, Phase, Source, WatchOptions};
use super::options::{MissingDevice, Reads};
use super::test_lab::{RP, SUBSCRIBE_COV, ai};
use super::test_site::{Sent, Site, exactly, point, router, station};
use super::{PointOptions, Why};
use crate::client::batch::isolate::{self, Ask, Probes, Reply, Way};
use crate::client::batch::{BatchRow, Cut, Room};
use crate::client::contact::{Contact, Job, Kind};
use crate::client::tries::Tries;
use crate::limits::RequestLimits;

/// The APDU timeouts, in seconds, and their retries.
const REQUESTS: [(u64, u8); 2] = [(6, 3), (3, 0)];

const MINUTE: Duration = Duration::from_secs(60);

/// Longer than the client remembers a device.
const QUARTER: Duration = Duration::from_secs(15 * 60);

const STEP: Duration = Duration::from_millis(500);

/// The default interval.
const EVERY: Duration = Duration::from_secs(10);

/// Everything goes to a device every 15 minutes: a poll, or a renewal of a
/// subscription, the first at that time too ([`site`]).
fn options(subscribe: bool) -> WatchOptions {
    WatchOptions {
        subscribe,
        reads: Reads::value(),
        poll_every: QUARTER,
        lifetime: Lifetime::new(960).unwrap(),
        missing: MissingDevice::Fail,
        ..WatchOptions::default()
    }
}

async fn site(devices: u8, options: WatchOptions, (timeout, retries): (u64, u8)) -> Site {
    let requests = RequestSettings::new()
        .with_apdu_timeout(Duration::from_secs(timeout))
        .with_apdu_retries(retries);
    let limits = RequestLimits::new(0);
    limits.renew_together();
    Site::start(devices, options, requests, limits).await
}

/// Each lease is live for `run`.
async fn live(leases: &[Lease], run: Duration, what: &str) {
    let until = Instant::now() + run;
    while Instant::now() < until {
        for lease in leases {
            let snapshot = lease.snapshot();
            assert_eq!(snapshot.state, Phase::Live, "{what}: {snapshot:?}");
        }
        tokio::time::sleep(STEP).await;
    }
}

fn lost(sent: &[Sent]) -> usize {
    sent.iter().filter(|sent| sent.lost).count()
}

/// One device is polled every 15 minutes, and one only subscribed and
/// renewed as often; neither announces itself. The client has forgotten the
/// way each time. For two hours every request goes out and is answered, and
/// no point changes state.
#[tokio::test(start_paused = true)]
async fn a_way_forgotten_between_two_requests_changes_nothing() {
    for requests in REQUESTS {
        for subscribe in [false, true] {
            let what = format!("{requests:?}, subscribing {subscribe}");
            let site = site(2, options(subscribe), requests).await;
            let leases = site.watch(1, 3);
            tokio::time::sleep(STEP).await;
            for _ in 0..8 {
                live(&leases, QUARTER - MINUTE, &what).await;
                site.forget().await;
                let from = Instant::now();
                live(&leases, MINUTE, &what).await;
                let sent = site.sent(from);
                let most = if subscribe { 3 } else { 1 };
                assert_eq!((sent.len(), lost(&sent)), (most, 0), "{what}: {sent:?}");
            }
            assert_eq!(site.held(1), if subscribe { 3 } else { 0 }, "{what}");
            drop(leases);
            tokio::time::sleep(STEP).await;
            assert_eq!(site.held(1), 0, "{what}: cancelled");
            site.stop().await;
        }
    }
}

/// The router's address changes, and the client learns it as the device
/// announces itself: the next request takes the new way, a poll, a renewal
/// and the cancel of the subscription alike. So does one that comes after
/// the client has forgotten that way too.
#[tokio::test(start_paused = true)]
async fn the_next_request_takes_a_new_way() {
    for requests in REQUESTS {
        for subscribe in [false, true] {
            // Learnt a minute after the last request, or a minute before the
            // next.
            for early in [true, false] {
                let what = format!("{requests:?}, subscribing {subscribe}, early {early}");
                let site = site(2, options(subscribe), requests).await;
                let leases = site.watch(1, 1);
                tokio::time::sleep(STEP).await;
                live(&leases, QUARTER + MINUTE, &what).await;
                site.device(1, |device| device.via = 1);
                let wait = if early { STEP } else { QUARTER - 3 * MINUTE };
                live(&leases, wait, &what).await;
                site.announce(1).await;
                let from = Instant::now();
                live(&leases, STEP, &what).await;
                assert!(site.knows(1).await, "{what}");
                if early {
                    site.forget().await;
                }
                live(&leases, QUARTER - wait, &what).await;
                // Beside the questions which device announced itself there,
                // and whether it restarted.
                let mut sent = site.sent(from);
                sent.retain(|sent| sent.service != RP);
                if subscribe && early {
                    // The client itself renews, with no way but its last:
                    // the ask that follows goes the way the hub kept.
                    let tries = usize::from(requests.1) + 1;
                    assert_eq!(lost(&sent), tries, "{what}: {sent:?}");
                    assert!(sent[..tries].iter().all(|sent| sent.via == 0), "{what}");
                } else {
                    assert_eq!((sent.len(), lost(&sent)), (1, 0), "{what}: {sent:?}");
                }
                drop(leases);
                tokio::time::sleep(STEP).await;
                assert_eq!(site.held(1), 0, "{what}");
                let sent = site.sent(from);
                let old = sent.iter().filter(|sent| sent.via == 0).count();
                assert_eq!(old, lost(&sent), "{what}: {sent:?}");
                site.stop().await;
            }
        }
    }
}

/// Another device on the network announces itself through another router
/// than before: the way there is the same for all of them, those named with
/// their address too.
#[tokio::test(start_paused = true)]
async fn another_device_shows_the_new_way() {
    let points = [point, exactly];
    for (requests, point) in REQUESTS.into_iter().flat_map(|r| points.map(|p| (r, p))) {
        let site = site(3, options(false), requests).await;
        let leases = [1, 2].map(|n| site.hub.watch(point(n, 1)).unwrap());
        tokio::time::sleep(STEP).await;
        live(&leases, QUARTER - MINUTE, "before").await;
        site.forget().await;
        for n in 1..=3 {
            site.device(n, |device| device.via = 1);
        }
        // The client learns device 3's row alone.
        site.announce(3).await;
        let from = Instant::now();
        live(&leases, 2 * MINUTE, "after").await;
        assert!(site.knows(3).await && !site.knows(1).await);
        let sent = site.sent(from);
        assert_eq!((sent.len(), lost(&sent)), (2, 0), "{sent:?}");
        drop(leases);
        site.stop().await;
    }
}

/// Another device announces itself through a router that leads to it and not
/// to this one, which the client has forgotten. The first request that goes
/// there is lost with its attempts, and the next goes the way that was
/// answered last: the device stays live, however often that announcement
/// comes. If it did lead there, as the device went behind that router too,
/// none is lost.
#[tokio::test(start_paused = true)]
async fn a_wrong_announcement_costs_one_request() {
    for requests in REQUESTS {
        for moved in [false, true] {
            let what = format!("{requests:?}, moved {moved}");
            let options = WatchOptions {
                poll_every: EVERY,
                ..options(false)
            };
            let site = site(2, options, requests).await;
            let leases = [site.lease(1, 1)];
            // Between two polls.
            tokio::time::sleep(MINUTE + EVERY / 2).await;
            site.forget().await;
            site.device(2, |device| device.via = 1);
            site.device(1, |device| device.via = usize::from(moved));
            let from = Instant::now();
            for announced in 1..=3 {
                site.announce(2).await;
                live(&leases, 5 * MINUTE, &what).await;
                let sent = site.sent(from);
                let attempts = usize::from(requests.1) + 1;
                let one_each = if moved { 0 } else { announced * attempts };
                assert_eq!(lost(&sent), one_each, "{what}: {sent:?}");
            }
            assert!(!site.knows(1).await, "{what}");
            drop(leases);
            site.stop().await;
        }
    }
}

/// The same while the device is silent. It is found by one of the first three
/// asks once it answers again, wherever it is then: no way has more than two
/// in a row.
#[tokio::test(start_paused = true)]
async fn a_silent_device_is_asked_both_ways() {
    for requests in REQUESTS {
        for moved in [false, true] {
            // An odd and an even number of asks before that.
            for asked in [5, 6] {
                let what = format!("{requests:?}, moved {moved}, {asked} minutes");
                let options = WatchOptions {
                    poll_every: EVERY,
                    ..options(false)
                };
                let site = site(2, options, requests).await;
                let lease = site.lease(1, 1);
                tokio::time::sleep(MINUTE).await;
                site.device(1, |device| device.silent = true);
                site.forget().await;
                site.device(2, |device| device.via = 1);
                site.announce(2).await;
                tokio::time::sleep(asked * MINUTE).await;
                assert_eq!(lease.snapshot().state, Phase::Unreachable, "{what}");
                site.device(1, |device| {
                    (device.silent, device.via) = (false, usize::from(moved));
                });
                let from = Instant::now();
                while lease.snapshot().state != Phase::Live {
                    assert!(from.elapsed() <= 4 * MINUTE, "{what}");
                    tokio::time::sleep(STEP).await;
                }
                let sent = site.sent(from);
                assert!(lost(&sent) <= 5, "{what}: {sent:?}");
                live(&[lease], 5 * MINUTE, &what).await;
                site.stop().await;
            }
        }
    }
}

/// The client still has the row of a device by the old router as another one,
/// which it has none of, announces itself through the new one, and requests go
/// by the row. Once the client has forgotten that too they go the new way,
/// which is the newer one: also if the old one led there for a while yet, and
/// the other device only announces itself the same way again.
#[tokio::test(start_paused = true)]
async fn a_row_that_outlives_its_router_doesnt_keep_the_old_way() {
    for requests in REQUESTS {
        for answered in [false, true] {
            let what = format!("{requests:?}, answered {answered}");
            let options = WatchOptions {
                poll_every: EVERY,
                ..options(false)
            };
            let site = site(2, options, requests).await;
            let lease = site.lease(1, 1);
            tokio::time::sleep(STEP).await;
            site.forget().await;
            site.announce(1).await;
            site.device(2, |device| device.via = 1);
            if answered {
                site.announce(2).await;
                tokio::time::sleep(MINUTE).await;
                assert_eq!(lease.snapshot().state, Phase::Live, "{what}");
            }
            // The old router is gone.
            site.device(1, |device| device.via = 1);
            site.announce(2).await;
            tokio::time::sleep(3 * MINUTE).await;
            assert!(site.knows(1).await, "{what}");
            let now = lease.snapshot();
            assert_eq!(now.state, Phase::Unreachable, "{what}: {now:?}");
            site.forget().await;
            // An ask that is out keeps its way.
            tokio::time::sleep(Duration::from_secs(requests.0) * 4).await;
            let from = Instant::now();
            // Asked once a minute.
            tokio::time::sleep(MINUTE + EVERY).await;
            live(&[site.lease(1, 1)], MINUTE, &what).await;
            let sent = site.sent(from);
            assert_eq!(lost(&sent), 0, "{what}: {sent:?}");
            assert!(sent.iter().all(|sent| sent.via == 1), "{what}: {sent:?}");
            drop(lease);
            site.stop().await;
        }
    }
}

/// A start waits for its turn behind another request there, and meanwhile the
/// device goes behind another router and says so. The start goes that way.
#[tokio::test(start_paused = true)]
async fn a_start_takes_the_way_there_is_as_its_turn_comes() {
    for reads in [Reads::value(), Reads::points()] {
        let options = WatchOptions {
            reads,
            ..options(false)
        };
        let site = site(2, options, REQUESTS[0]).await;
        let other = station(2);
        let turn = site.client.limits().turn(&other).await.unwrap();
        let from = Instant::now();
        let lease = site.lease(1, 1);
        tokio::time::sleep(STEP).await;
        site.forget().await;
        site.device(1, |device| device.via = 1);
        site.announce(1).await;
        tokio::time::sleep(STEP).await;
        assert_eq!(site.sent(from), []);
        drop(turn);
        tokio::time::sleep(STEP).await;
        live(&[lease], MINUTE, "started").await;
        let sent = site.sent(from);
        assert!(!sent.is_empty() && lost(&sent) == 0, "{sent:?}");
        site.stop().await;
    }
}

/// So do a start's later requests: the question which instance the device is,
/// and a subscription, which waited behind another request as its first read
/// was answered.
#[tokio::test(start_paused = true)]
async fn a_question_and_a_subscription_take_the_way_there_is_too() {
    let site = site(2, options(true), REQUESTS[0]).await;
    let (low, limits) = (site.client.low_level(), site.client.limits());
    let [device, other] = [1, 2].map(station);
    site.forget().await;
    let contact = Arc::new(Contact::of(low, device.clone()));
    contact.learn(&router(0));
    let turn = limits.turn(&other).await.unwrap();
    let asks = Job::new(Arc::clone(&contact), Kind::Usual);
    let asks = asks.run(site.client.ask_instance(&device));
    let moves = async {
        tokio::time::sleep(STEP).await;
        site.device(1, |device| device.via = 1);
        contact.learn(&router(1));
        drop(turn);
    };
    let (named, ()) = tokio::join!(asks, moves);
    assert_eq!(named.unwrap(), 2001);

    site.device(1, |device| (device.via, device.late) = (0, 2 * STEP));
    site.announce(1).await;
    tokio::time::sleep(STEP).await;
    let from = Instant::now();
    let lease = site.lease(1, 1);
    tokio::time::sleep(STEP).await;
    let turn = limits.turn(&other).await.unwrap();
    assert_eq!(site.sent(from).len(), 1, "its first read alone");
    // The client has no row of it, which would be taken first.
    site.forget().await;
    for n in [1, 2] {
        site.device(n, |device| device.via = 1);
    }
    site.announce(2).await;
    tokio::time::sleep(STEP).await;
    drop(turn);
    tokio::time::sleep(4 * STEP).await;
    assert_eq!(lease.snapshot().source, Some(Source::Cov));
    let sent = site.sent(from);
    assert_eq!((lost(&sent), site.held(1)), (0, 1), "{sent:?}");
    drop(lease);
    site.stop().await;
}

/// A poll's batches go by the way that was found before the first. If one is
/// answered that is the way kept, though another was shown and looked up
/// since. What is asked alone goes the way there is as its turn comes.
#[tokio::test(start_paused = true)]
async fn an_answer_shows_the_way_its_own_request_went() {
    let value = (PropertyIdentifier::PRESENT_VALUE, None);
    let row = |input| BatchRow {
        key: input,
        object: ai(input),
        wanted: vec![value],
        one_by_one: 1,
        origin: None,
        cut: Cut::No,
    };
    let ask = Ask {
        key: 1,
        object: ai(1),
        property: value,
    };
    let site = site(1, options(false), REQUESTS[0]).await;
    let (low, limits, device) = (site.client.low_level(), site.client.limits(), station(1));
    let contact = Arc::new(Contact::of(low, device.clone()));
    let [old, new] = [0, 1].map(router);
    let tries = Tries::default();
    let probes = Probes {
        question: None,
        targets: Vec::new(),
        doubtful: Vec::new(),
        count: 0,
        in_full: false,
        unheard: Vec::new(),
        tries: tries.clone(),
    };
    let asked = async {
        let way = Way::to(low, limits, &device, &tries).await.unwrap();
        site.forget().await;
        for rpm in [true, false] {
            contact.learn(&new);
            // Looked up for something else, as for a cancel.
            Way::to(low, limits, &device, &tries).await.unwrap();
            let rows = [row(1), row(2)];
            let read = isolate::read(&way, Room::default(), &rows, rpm, &probes).await;
            assert!(read.unwrap().found.is_none(), "{rpm}");
            assert_eq!(contact.router().as_ref(), Some(&old), "{rpm}");
        }
        site.device(1, |device| device.via = 1);
        contact.learn(&new);
        let reply = way.ask(&ask, way.needed()).await;
        assert!(matches!(reply, Reply::Answer(Ok(_))), "{reply:?}");
        assert_eq!(contact.router().as_ref(), Some(&new));
    };
    Job::new(Arc::clone(&contact), Kind::Usual).run(asked).await;
    site.stop().await;
}

/// A subscribed point loses its slot to one of a higher priority: its cancel
/// goes the way its last renewal went, not the way it was made.
#[tokio::test(start_paused = true)]
async fn a_slot_is_freed_the_way_last_used() {
    for requests in REQUESTS {
        let options = WatchOptions {
            max_subscriptions: Some(1),
            ..options(true)
        };
        let site = site(1, options, requests).await;
        let first = site.lease(1, 1);
        tokio::time::sleep(STEP).await;
        assert_eq!(site.held(1), 1);
        tokio::time::sleep(QUARTER - 5 * MINUTE).await;
        // While the client has the device's row it holds to the router there,
        // and looks into it first.
        site.forget().await;
        site.device(1, |device| device.via = 1);
        site.announce(1).await;
        tokio::time::sleep(6 * MINUTE).await;
        let from = Instant::now();
        let better = PointOptions {
            priority: 1,
            ..PointOptions::default()
        };
        let watched = site.hub.watch_all(vec![(point(1, 2), better)]).unwrap();
        let second = &watched[0];
        tokio::time::sleep(MINUTE).await;
        let (first_now, second_now) = (first.snapshot(), second.snapshot());
        assert_eq!(first_now.state, Phase::Live, "{first_now:?}");
        assert!(matches!(first_now.why, Some(Why::Capped)), "{first_now:?}");
        assert_eq!(second_now.source, Some(Source::Cov), "{second_now:?}");
        let sent = site.sent(from);
        assert_eq!(lost(&sent), 0, "{sent:?}");
        assert!(sent.iter().all(|sent| sent.via == 1), "{sent:?}");
        assert_eq!(site.held(1), 1);
        drop((first, watched));
        tokio::time::sleep(STEP).await;
        assert_eq!(site.held(1), 0);
        site.stop().await;
    }
}

/// The device refuses the renewal of a subscription while the client has
/// forgotten the way: that is an answer. The point is polled the way the hub
/// kept, with the renewal's failure as its reason, and none of the device's
/// points becomes unreachable.
#[tokio::test(start_paused = true)]
async fn a_renewal_refused_with_the_way_forgotten_leaves_every_point_live() {
    for requests in REQUESTS {
        for points in [1, 2] {
            let what = format!("{requests:?}, {points} points");
            let options = WatchOptions {
                poll_every: MINUTE,
                ..options(true)
            };
            let site = site(1, options, requests).await;
            let first = site.watch(1, 1);
            tokio::time::sleep(MINUTE).await;
            let second = site.watch(1, points);
            live(&first, QUARTER - 2 * MINUTE + 5 * STEP, &what).await;
            site.forget().await;
            // The poll after it takes a moment.
            site.device(1, |device| {
                (device.refuses_cov, device.late) = (true, 2 * STEP);
            });
            let from = Instant::now();
            live(&first, 4 * MINUTE, &what).await;
            live(&second, STEP, &what).await;
            let now = first[0].snapshot();
            assert_eq!(now.source, Some(Source::Poll), "{what}: {now:?}");
            assert!(matches!(now.why, Some(Why::Lapsed(_))), "{what}: {now:?}");
            let sent = site.sent(from);
            assert_eq!(lost(&sent), 0, "{what}: {sent:?}");
            let refused = sent.iter().filter(|sent| sent.service == SUBSCRIBE_COV);
            assert!(refused.count() >= 1, "{what}: {sent:?}");
            drop((first, second));
            site.stop().await;
        }
    }
}

/// The routers know no way to the network for a while, and refuse each
/// request there: the device counts as silent, and is back once they pass
/// requests again, though it never announces itself.
#[tokio::test(start_paused = true)]
async fn a_router_that_refuses_the_network_makes_a_silence_that_ends() {
    for requests in REQUESTS {
        for subscribe in [false, true] {
            let what = format!("{requests:?}, subscribing {subscribe}");
            let options = WatchOptions {
                poll_every: EVERY,
                check_every: subscribe.then_some(EVERY),
                ..options(subscribe)
            };
            let site = site(1, options, requests).await;
            let leases = site.watch(1, 3);
            tokio::time::sleep(MINUTE).await;
            live(&leases, STEP, &what).await;
            site.devices.lock().unwrap().cut = true;
            tokio::time::sleep(MINUTE).await;
            for lease in &leases {
                let now = lease.snapshot();
                assert_eq!(now.state, Phase::Unreachable, "{what}: {now:?}");
            }
            let from = Instant::now();
            tokio::time::sleep(2 * QUARTER).await;
            assert!(leases.iter().all(|lease| {
                let now = lease.snapshot();
                now.state == Phase::Unreachable && !matches!(now.why, Some(Why::Missing))
            }));
            // A request each wait, not one after another.
            let sent = site.sent(from).len();
            assert!((20..=80).contains(&sent), "{what}: {sent}");
            site.devices.lock().unwrap().cut = false;
            tokio::time::sleep(2 * MINUTE).await;
            live(&leases, MINUTE, &what).await;
            drop(leases);
            site.stop().await;
        }
    }
}

/// Of a subscription that is asked for again as nothing answers, the device
/// may take the first request late: both are the point's one, and its cancel
/// ends it. So the device holds none that nobody knows of.
#[tokio::test(start_paused = true)]
async fn a_subscription_asked_for_again_is_one() {
    let requests = REQUESTS[0];
    let one = Duration::from_secs(requests.0);
    let site = site(1, options(true), requests).await;
    // It is read at once, and slow from then on: each answer comes as the
    // next attempt has gone.
    site.device(1, |device| device.late = one * 3 / 2);
    let leases = site.watch(1, 2);
    tokio::time::sleep(5 * MINUTE).await;
    for lease in &leases {
        let now = lease.snapshot();
        assert_eq!(
            (now.state, now.source),
            (Phase::Live, Some(Source::Cov)),
            "{now:?}"
        );
    }
    let sent = site.sent(Instant::now() - 5 * MINUTE);
    let asked = sent.iter().filter(|sent| sent.service == SUBSCRIBE_COV);
    assert!(asked.count() > 2, "{sent:?}");
    let processes: Vec<_> = {
        let devices = site.devices.lock().unwrap();
        devices.by[&1].held.keys().copied().collect()
    };
    let objects: Vec<_> = processes.iter().map(|(_, object)| *object).collect();
    assert_eq!(objects, [ai(1), ai(2)], "{processes:?}");
    drop(leases);
    tokio::time::sleep(MINUTE).await;
    assert_eq!(site.held(1), 0);
    site.stop().await;
}

/// The device takes a subscription too late for the hub, and refuses it as
/// it is asked for again: the point is polled for that, and still the device
/// may hold the first. It is cancelled as the watch ends.
#[tokio::test(start_paused = true)]
async fn a_subscription_taken_late_and_then_refused_is_cancelled() {
    let requests = REQUESTS[0];
    let one = Duration::from_secs(requests.0);
    let site = site(1, options(true), requests).await;
    site.device(1, |device| device.late = one * 3 / 2);
    let leases = site.watch(1, 1);
    while site.held(1) == 0 {
        tokio::time::sleep(STEP / 5).await;
    }
    site.device(1, |device| {
        (device.refuses_cov, device.late) = (true, Duration::ZERO);
    });
    tokio::time::sleep(MINUTE).await;
    let now = leases[0].snapshot();
    assert_eq!(now.state, Phase::Live, "{now:?}");
    assert!(matches!(now.why, Some(Why::Refused(_))), "{now:?}");
    assert_eq!(site.held(1), 1);
    drop(leases);
    tokio::time::sleep(MINUTE).await;
    assert_eq!(site.held(1), 0);
    site.stop().await;
}

mod two;
