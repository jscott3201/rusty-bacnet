//! A device that answers nothing: every point unreachable at once, for as
//! long as it lasts, one probe after each wait, and a poll as soon as one is
//! answered.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_client::client::outcome::Origin;
use tokio::time::Instant;

use super::super::hub::{Backoff, Lease, MissingDevice, Phase, Samples, WatchOptions};
use super::super::test_cases::by_case;
use super::super::test_lab::{LAB, RP, RPM, ai, object, routed_at, settle};
use super::super::{Binding, Point, Why};
use super::{
    Case, EVERY, LONG, REQUESTS, Requests, TICK, is_live, is_unreachable, live, polling, together,
    unanswered, wait,
};

/// A device that answers nothing any more, or never did, is found so after
/// one budget and one timeout for each probe, counted from when the request
/// goes, and all of its points are unreachable together. One that never
/// answered has a whole budget for the last probe, as it may be slow, and the
/// question after it if that was for the only point asked. Then one probe goes
/// after each wait, twice as long as the last up to a minute, and each one
/// unanswered gives every point a sample that says so.
#[tokio::test(start_paused = true)]
async fn a_silent_device_takes_every_point_at_once() {
    for requests in REQUESTS {
        for (silent_after, answered) in [(1, true), (1, false), (3, true), (3, false)] {
            let options = WatchOptions {
                silent_after,
                ..polling()
            };
            let mut case = Case::start(7, options, requests).await;
            case.lab.quirks.muted.store(!answered, Ordering::Relaxed);
            let mut from = Instant::now();
            let leases = case.watch(7);
            let mut samples: Vec<_> = leases.iter().map(Lease::samples).collect();
            if answered {
                tokio::time::sleep(EVERY * 3 / 2).await;
                case.lab.quirks.muted.store(true, Ordering::Relaxed);
                from = Instant::now();
                wait(EVERY, "a poll", || case.lab.sent(RPM, from) > 0).await;
                from = case.polls(from)[0];
            }
            let request = if answered { case.budget } else { case.first() };
            let last = if answered { case.one } else { case.budget };
            // The question alone, which none of the probes was.
            let question = u8::from(!answered && silent_after == 1);
            let within = request + case.one * u32::from(silent_after - 1 + question) + last;
            wait(within + EVERY, "silent", || together(&leases)).await;
            let took = from.elapsed();
            assert!(took <= within + 2 * TICK, "{requests:?} {took:?}");
            assert!(took + TICK >= within, "{requests:?} {took:?}");
            for lease in &leases {
                let why = lease.snapshot().why;
                match answered {
                    true => assert_eq!(why, Some(Why::PollOnly), "the reason it had"),
                    false => assert!(matches!(why, Some(Why::NoAnswer(_))), "{why:?}"),
                }
            }
            let reads = case.reads();
            let probes = reads.iter().filter(|read| read.service == RP);
            let count = silent_after + question;
            assert_eq!(probes.clone().count(), usize::from(count));
            for (probe, left) in probes.zip((0..count).rev()) {
                let full = left == question && !answered;
                let retries = if full { requests.1 } else { 0 };
                assert_eq!(probe.retries, retries, "{requests:?}");
                assert_eq!(probe.origin, Origin::WatchPoll);
                assert!(probe.timed_out);
            }

            // One probe after each wait, and nothing else: no poll, no start.
            let from = Instant::now();
            let mut failed = |after: Instant| -> Vec<usize> {
                let count = |samples: &mut Samples| {
                    std::iter::from_fn(|| samples.try_next())
                        .filter(|sample| sample.at >= after && sample.values.is_err())
                        .count()
                };
                samples.iter_mut().map(count).collect()
            };
            failed(from);
            tokio::time::sleep(Duration::from_secs(600)).await;
            assert_eq!(case.lab.sent(RPM, from), 0);
            let probes = case.reads();
            let probes = probes
                .iter()
                .filter(|read| read.origin == Origin::WatchPoll);
            // Waits of 10, 20, 40 s and then a minute, but behind a router
            // three times what a fourth, with every attempt, took; so did that
            // which found out that one never answered.
            let probes = probes.count();
            let fewest = match (case.is_routed(), answered) {
                (false, _) => 10,
                (true, true) => 9,
                (true, false) => 8,
            };
            assert!((fewest..=12).contains(&probes), "{requests:?}: {probes}");
            assert!(together(&leases));
            // The last probe may be out still.
            for failed in failed(from) {
                assert!(failed == probes || failed + 1 == probes, "{failed}");
            }

            // Polled at once when it answers, and started where it wasn't.
            case.lab.quirks.muted.store(false, Ordering::Relaxed);
            let back = || leases.iter().all(is_live);
            let took = wait(Duration::from_secs(70), "back", back).await;
            assert!(took <= Duration::from_secs(61) + case.one, "{took:?}");
            let oldest = live(&leases.iter().collect::<Vec<_>>(), 6 * EVERY).await;
            assert!(oldest <= EVERY + TICK, "{oldest:?}");
            drop(leases);
            case.lab.stop().await;
        }
    }
}

/// With [`WatchOptions::silent_after`] at 2, a lost poll and one lost probe
/// don't make the device silent; two lost probes do. At 1 one does.
#[tokio::test(start_paused = true)]
async fn as_many_probes_as_asked_for_are_lost_before_a_device_is_silent() {
    for requests in REQUESTS {
        for (silent_after, lost_probes, silent) in [(2, 1, false), (2, 2, true), (1, 1, true)] {
            let options = WatchOptions {
                silent_after,
                ..polling()
            };
            let case = Case::start(3, options, requests).await;
            let leases = case.watch(3);
            tokio::time::sleep(EVERY * 3 / 2).await;
            let tries = usize::from(requests.1) + 1;
            case.lab.silent(|quirk| quirk.next = tries + lost_probes);
            let from = Instant::now();
            let mut seen = false;
            for _ in 0..240 {
                seen |= together(&leases);
                tokio::time::sleep(TICK).await;
            }
            assert_eq!(seen, silent, "{requests:?} {silent_after} {lost_probes}");
            // Each probe asked something else.
            let lost = case.lab.lost(from);
            let probes = &lost[lost.len() - lost_probes..];
            assert!(probes.iter().all(|probe| probe.service == RP));
            assert!(
                probes
                    .windows(2)
                    .all(|two| two[0].objects != two[1].objects)
            );
            drop(leases);
            case.lab.stop().await;
        }
    }
}

/// What the device doesn't answer for never keeps it silent: the question
/// which instance it is, the first of its points, or all of them but one
/// that was known to be silent before.
#[tokio::test(start_paused = true)]
async fn no_probe_target_hides_a_device_that_is_back() {
    for requests in REQUESTS {
        for (wildcard, objects) in [
            (true, vec![]),
            (false, vec![ai(1)]),
            (true, vec![ai(1), ai(2)]),
        ] {
            for started in [true, false] {
                let case = Case::start(3, polling(), requests).await;
                let quirk = |on: bool| {
                    case.lab.silent(|silent| {
                        silent.wildcard = wildcard && on;
                        silent.objects = if on { objects.clone() } else { Vec::new() };
                    });
                };
                case.lab.quirks.muted.store(!started, Ordering::Relaxed);
                let leases = case.watch(3);
                tokio::time::sleep(EVERY * 3 / 2).await;
                case.lab.quirks.muted.store(true, Ordering::Relaxed);
                wait(EVERY * 8, "silent", || together(&leases)).await;
                tokio::time::sleep(Duration::from_secs(120)).await;
                quirk(true);
                case.lab.quirks.muted.store(false, Ordering::Relaxed);
                // Found by the question, the third probe at the latest; or,
                // where that is ignored, within one turn of the three points,
                // which have three of every eight probes.
                let probes = if wildcard { 8 } else { 3 };
                let within =
                    probes * (Duration::from_secs(60) + case.one) + 6 * (case.budget + EVERY);
                wait(within, "back", || {
                    is_live(&leases[2])
                        && leases
                            .iter()
                            .zip([ai(1), ai(2), ai(3)])
                            .all(|(lease, of)| match objects.contains(&of) {
                                true => unanswered(lease),
                                false => is_live(lease),
                            })
                })
                .await;
                assert!(
                    !case.lab.client.wildcard_refused(&case.lab.at),
                    "it said nothing"
                );
                drop(leases);
                case.lab.stop().await;
            }
        }
    }
}

/// The one point that answered was silent before its device was: nothing
/// else is there to find the device by, so it is asked too.
#[tokio::test(start_paused = true)]
async fn a_device_that_answers_for_a_silent_point_alone_is_found() {
    let case = Case::start(2, polling(), REQUESTS[0]).await;
    case.lab.silent(|silent| silent.objects = vec![ai(2)]);
    let leases = case.watch(2);
    wait(3 * EVERY, "known", || unanswered(&leases[1])).await;
    case.lab.quirks.muted.store(true, Ordering::Relaxed);
    wait(3 * EVERY, "silent", || is_unreachable(&leases[0])).await;
    assert!(unanswered(&leases[1]), "it keeps its reason");
    case.lab.silent(|silent| {
        silent.objects = vec![ai(1)];
        silent.wildcard = true;
    });
    case.lab.quirks.muted.store(false, Ordering::Relaxed);
    wait(Duration::from_secs(240), "back", || is_live(&leases[1])).await;
    wait(6 * EVERY, "the other", || unanswered(&leases[0])).await;
    drop(leases);
    case.lab.stop().await;
}

/// A device silent for longer than the client remembers one it heard
/// nothing of: its points stay unreachable for the reason they had, and none
/// is given up or missing, polled or subscribed, whatever the hub does with
/// a device it knows no way to. Silent for half an hour, it is back within a
/// wait of its first answer.
async fn a_device_the_client_forgot_stays_unreachable(requests: Requests) {
    for missing in [MissingDevice::Poll, MissingDevice::Fail] {
        for subscribe in [false, true] {
            let options = WatchOptions {
                subscribe,
                missing,
                ..WatchOptions::default()
            };
            let case = Case::start(3, options, requests).await;
            case.lab.announce(LAB);
            let leases = case.watch(3);
            tokio::time::sleep(Duration::from_secs(30)).await;
            case.lab.quirks.muted.store(true, Ordering::Relaxed);
            // A subscribed point's renewal fails first. The others' wait, and
            // fail before their subscriptions end.
            wait(Duration::from_secs(400), "silent", || {
                leases.iter().all(is_unreachable)
            })
            .await;
            let reasons = || leases.iter().map(|lease| lease.snapshot().why);
            wait(Duration::from_secs(320), "over", || {
                let mut all = reasons();
                all.all(|why| match why {
                    Some(Why::Lapsed(_)) => subscribe,
                    Some(Why::PollOnly) => !subscribe,
                    _ => false,
                })
            })
            .await;
            let why: Vec<_> = reasons().collect();
            let until = Instant::now() + Duration::from_secs(25 * 60);
            while Instant::now() < until {
                assert!(leases.iter().all(is_unreachable));
                let now: Vec<_> = leases.iter().map(|l| l.snapshot().why).collect();
                assert_eq!(now, why, "the reason they had");
                tokio::time::sleep(EVERY).await;
            }
            let low = case.lab.client.low_level();
            assert!(low.discovered_devices().await.is_empty(), "forgotten");
            case.lab.quirks.muted.store(false, Ordering::Relaxed);
            let back = || leases.iter().all(is_live);
            wait(Duration::from_secs(65) + case.one, "back", back).await;
            drop(leases);
            settle().await;
            case.lab.stop().await;
        }
    }
}

by_case!(
    a_device_the_client_forgot_stays_unreachable in LONG:
    three_seconds, defaults, three_seconds_routed, defaults_routed,
);

/// A point added while its device is silent is unreachable at once, and has
/// the device probed without the wait; that probe unanswered, the wait goes
/// on as it was.
#[tokio::test(start_paused = true)]
async fn a_point_added_in_a_silence_has_the_device_probed_at_once() {
    let case = Case::start(3, polling(), REQUESTS[0]).await;
    case.lab.quirks.muted.store(true, Ordering::Relaxed);
    let first = case.watch(1);
    // Silent after 2 s, and probed after 10, 20 and 40 s more.
    tokio::time::sleep(Duration::from_secs(40)).await;
    let from = Instant::now();
    let probes = |from| case.lab.lost(from).len() + case.lab.sent(RP, from);
    assert_eq!(probes(from), 0);
    let mut leases = case.watch(2);
    settle().await;
    assert!(is_unreachable(&leases[1]), "{:?}", leases[1].snapshot());
    assert!(probes(from) >= 1, "probed at once");
    case.lab.quirks.muted.store(false, Ordering::Relaxed);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let third = case.watch(3);
    wait(Duration::from_secs(2), "all back", || {
        first.iter().chain(&leases).chain(&third).all(is_live)
    })
    .await;
    leases.clear();
    drop((first, third));
    case.lab.stop().await;
}

/// A device back after one short wait is polled at once, however long its
/// poll interval is.
#[tokio::test(start_paused = true)]
async fn a_device_that_is_back_is_polled_at_once() {
    for requests in REQUESTS {
        let short = Duration::from_secs(2);
        let options = WatchOptions {
            poll_every: Duration::from_secs(300),
            poll_backoff: Backoff {
                first: short,
                longest: Duration::from_secs(60),
            },
            ..polling()
        };
        let case = Case::start(3, options, requests).await;
        let leases = case.watch(3);
        wait(EVERY, "started", || leases.iter().all(is_live)).await;
        // One poll and one probe lost, and the next one, after the wait,
        // answered.
        let losses = usize::from(requests.1) + 2;
        case.lab.silent(|silent| silent.next = losses);
        let from = Instant::now();
        let within = Duration::from_secs(301) + case.budget;
        let lost = || case.lab.lost(from).len() == losses;
        wait(within, "the last loss", lost).await;
        let from = Instant::now();
        let read = |lease: &Lease| lease.snapshot().updated >= Some(from);
        let within = case.one + case.waits(short) + 2 * TICK;
        wait(within, "read again", || leases.iter().all(read)).await;
        assert!(leases.iter().all(is_live));
        drop(leases);
        case.lab.stop().await;
    }
}

/// The first start at an address behind a router is of a point that follows
/// a device: the one there refuses to say which it is, or names itself
/// another, so the point is not started. That was a way to the device all
/// the same: once the client forgets it, a point there is read by it, and
/// neither missing nor given up.
#[tokio::test(start_paused = true)]
async fn a_way_that_started_no_point_was_one() {
    let refused = Why::Unconfirmed;
    let another = Why::Replaced {
        watched: 2002,
        found: Some(2003),
    };
    for (missing, named, why) in [
        (MissingDevice::Poll, None, &refused),
        (MissingDevice::Poll, Some(2003), &another),
        (MissingDevice::Fail, None, &refused),
        (MissingDevice::Fail, Some(2003), &another),
    ] {
        let options = WatchOptions {
            missing,
            ..polling()
        };
        let case = Case::start(2, options, REQUESTS[0]).await;
        // Device 2002, by the table.
        case.lab.route().await;
        *case.lab.quirks.elsewhere.lock().unwrap() = named;
        let follows = Binding::Follows {
            instance: 2002,
            network: Some(9),
        };
        let held = case.lab.hub.watch(Point {
            device: follows,
            ..object(ai(1))
        });
        let held = held.unwrap();
        tokio::time::sleep(3 * EVERY).await;
        assert_eq!(held.snapshot().why.as_ref(), Some(why));
        case.lab.client.low_level().clear_devices().await;
        let pinned = case.lab.hub.watch(Point {
            device: Binding::At(routed_at()),
            ..object(ai(1))
        });
        let pinned = pinned.unwrap();
        settle().await;
        for _ in 0..240 {
            let snapshot = pinned.snapshot();
            assert_eq!(snapshot.state, Phase::Live, "{snapshot:?}");
            tokio::time::sleep(TICK).await;
        }
        drop((held, pinned));
        settle().await;
        case.lab.stop().await;
    }
}
