//! What a silence leaves behind, and the ways back from it: no question, no
//! probe, no slow answer and no failure of the client's own keeps a point
//! from being read again, or has the hub ask without end. Each case was a
//! fault of the first build of #3188.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_types::enums::PropertyIdentifier;
use tokio::time::Instant;

use super::super::hub::{Backoff, Hub, Lease, MissingDevice, Phase, Source, WatchOptions};
use super::super::test_cases::by_case;
use super::super::test_lab::{Place, RP, RPM, SUBSCRIBE_COV, ai, object, routed_at, settle};
use super::super::{Binding, Point, PointOptions, Why};
use super::{
    Case, EVERY, REQUESTS, Requests, TICK, asks_between, is_live, is_unreachable, live, polling,
    unanswered, values, wait,
};

const HOUR: Duration = Duration::from_secs(3600);
const MINUTE: Duration = Duration::from_secs(60);

/// How late a slow device answers: after one APDU timeout, within two.
fn slow(one: Duration) -> Duration {
    one * 3 / 2
}

/// The timings under which a slow device's answer is taken at all.
const RETRIED: [Requests; 3] = [
    (1, 3, Place::Local),
    (6, 3, Place::Local),
    (6, 3, Place::Routed),
];

/// Stops a hub that asks without end, `more` requests from now.
fn stop_after(case: &Case, more: usize) {
    let budget = tried(case) + more;
    case.lab.quirks.budget.store(budget, Ordering::Relaxed);
}

/// The requests tried so far, those the link refused included.
fn tried(case: &Case) -> usize {
    case.lab.services().len() + case.lab.quirks.unsent.load(Ordering::Relaxed)
}

/// Every lease's point is read or notified again.
fn all_live(leases: &[Lease]) -> bool {
    leases.iter().all(is_live)
}

/// A device that left the question which instance it is unanswered, and
/// refuses it an hour later when it is asked alone: that settles it. With
/// points subscribed only, it is asked once; with polled ones, the gap
/// after a poll is free again for a silent object, which is found.
#[tokio::test(start_paused = true)]
async fn a_question_refused_when_asked_alone_is_settled() {
    for subscribe in [true, false] {
        let options = WatchOptions {
            subscribe,
            ..WatchOptions::default()
        };
        let case = Case::start(3, options, REQUESTS[1]).await;
        case.lab.silent(|silent| silent.wildcard = true);
        case.lab.strange().await;
        let leases = case.watch(3);
        wait(MINUTE, "started", || all_live(&leases)).await;
        tokio::time::sleep(HOUR - 2 * MINUTE).await;
        case.lab.silent(|silent| silent.wildcard = false);
        case.lab
            .quirks
            .refuse_wildcard
            .store(true, Ordering::Relaxed);
        if subscribe {
            let from = Instant::now();
            stop_after(&case, 1000);
            tokio::time::sleep(HOUR).await;
            assert_eq!(case.lab.sent(RP, from), 1, "asked once");
        } else {
            case.lab.silent(|silent| silent.objects = vec![ai(2)]);
            wait(MINUTE, "known", || unanswered(&leases[1])).await;
            tokio::time::sleep(5 * MINUTE).await;
            case.lab.silent(|silent| silent.objects.clear());
            wait(MINUTE + EVERY + TICK, "back", || is_live(&leases[1])).await;
        }
        drop(leases);
        settle().await;
        case.lab.stop().await;
    }
}

/// A device that rejects a poll with the question which instance it is, and
/// ignores the question alone: it is there all the same, so after a lost
/// poll the next probe asks for something else.
#[tokio::test(start_paused = true)]
async fn a_question_refused_in_a_poll_and_ignored_alone_hides_no_device() {
    for requests in REQUESTS {
        let case = Case::start(3, polling(), requests).await;
        let quirks = &case.lab.quirks;
        quirks.reject_wildcard_rpm.store(true, Ordering::Relaxed);
        case.lab.silent(|silent| silent.wildcard_alone = true);
        let leases = case.watch(3);
        tokio::time::sleep(EVERY * 5 / 2).await;
        assert!(all_live(&leases));
        case.lab
            .silent(|silent| silent.next = usize::from(requests.1) + 1);
        let silent = || leases.iter().any(is_unreachable);
        wait(EVERY + case.budget + case.one + TICK, "silent", silent).await;
        let within = case.waits(EVERY) + TICK;
        wait(within, "back", || all_live(&leases)).await;
        drop(leases);
        case.lab.stop().await;
    }
}

/// A device that needs longer than one APDU timeout, and less than two, is
/// back after a silence as soon as any other: an ask of it gets as many
/// attempts as its polls needed.
#[tokio::test(start_paused = true)]
async fn a_slow_device_is_back_after_a_silence() {
    for requests in RETRIED {
        for subscribe in [false, true] {
            let options = WatchOptions {
                subscribe,
                ..WatchOptions::default()
            };
            let mut case = Case::start(3, options, requests).await;
            case.lab.quirks.late.lock().unwrap().all = slow(case.one);
            let leases = case.watch(3);
            wait(2 * MINUTE, "started", || all_live(&leases)).await;
            case.lab.quirks.muted.store(true, Ordering::Relaxed);
            if subscribe {
                // Found by a renewal.
                wait(6 * MINUTE, "silent", || leases.iter().all(is_unreachable)).await;
            } else {
                let within = EVERY + case.budget + 2 * case.one + 2 * TICK;
                wait(within, "silent", || leases.iter().all(is_unreachable)).await;
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
            case.reads();
            case.lab.quirks.muted.store(false, Ordering::Relaxed);
            // The wait it is in, the probe, and a poll.
            let within = Duration::from_secs(40) + 4 * case.one;
            wait(within, "back", || all_live(&leases)).await;
            drop(leases);
            settle().await;
            case.lab.stop().await;
        }
    }
}

/// A device that got slow in its silence, so that nothing it answered
/// before says so: every fourth probe goes with the client's whole budget
/// and finds it.
#[tokio::test(start_paused = true)]
async fn a_device_that_got_slow_in_its_silence_is_found() {
    for requests in RETRIED {
        for before in [EVERY / 2, 10 * MINUTE] {
            let case = Case::start(3, polling(), requests).await;
            let leases = case.watch(3);
            tokio::time::sleep(EVERY / 2).await;
            case.lab.quirks.muted.store(true, Ordering::Relaxed);
            let silent = || leases.iter().all(is_unreachable);
            wait(EVERY + case.budget + case.one + TICK, "silent", silent).await;
            tokio::time::sleep(before).await;
            // As slow as the budget takes.
            let late = case.budget - case.one / 2;
            case.lab.quirks.late.lock().unwrap().all = late;
            case.lab.quirks.muted.store(false, Ordering::Relaxed);
            let within = 4 * (MINUTE + case.one) + 2 * case.budget;
            wait(within, "back", || all_live(&leases)).await;
            drop(leases);
            case.lab.stop().await;
        }
    }
}

/// An object slower than the rest of its device: a lost poll, looked into
/// one point at a time, doesn't make it a silent one, though the probe
/// before it was answered in time. On a device behind a router, whose other
/// points were just answered at once, it starts as the first longer ask of
/// it goes, the fourth.
#[tokio::test(start_paused = true)]
async fn a_slow_object_survives_a_lost_poll() {
    for requests in RETRIED {
        let case = Case::start(3, polling(), requests).await;
        case.lab.quirks.late.lock().unwrap().object = Some((ai(2), slow(case.one)));
        let leases = case.watch(3);
        let within = if case.is_routed() { 5 * MINUTE } else { MINUTE };
        wait(within, "started", || all_live(&leases)).await;
        tokio::time::sleep(2 * EVERY).await;
        for _ in 0..3 {
            case.lab
                .silent(|silent| silent.next = usize::from(requests.1) + 1);
            live(&leases.iter().collect::<Vec<_>>(), 6 * EVERY).await;
        }
        drop(leases);
        case.lab.stop().await;
    }
}

/// A silent object that answers again, but slowly: every fourth ask gets as
/// many attempts as end one timeout after the next poll is due, so it is
/// found if it answers in that time, and no healthy point is later for it
/// than by one timeout. At the defaults that is two attempts between polls
/// 10 s apart, so an object that needs three is not found there; with a
/// minute between polls it is, and so is one on a device with nothing else
/// to poll.
#[tokio::test(start_paused = true)]
async fn a_silent_object_that_got_slow_is_found_between_the_polls() {
    let (ten, sixty) = (EVERY, MINUTE);
    // The interval, the attempts it needs, whether others are polled, and
    // whether it is found.
    for (every, needs, polled, found) in [
        (ten, 2, true, true),
        (ten, 3, true, false),
        (sixty, 4, true, true),
        (ten, 4, false, true),
    ] {
        let options = WatchOptions {
            poll_every: every,
            ..polling()
        };
        let case = Case::start(3, options, REQUESTS[2]).await;
        case.lab.silent(|silent| silent.objects = vec![ai(2)]);
        let leases = if polled {
            case.watch(3)
        } else {
            let mut leases = case.watch(2);
            leases.remove(0);
            leases
        };
        let slow = usize::from(polled);
        let healthy: Vec<&Lease> = [0, 2].iter().filter_map(|n| leases.get(*n)).collect();
        let healthy = if polled { healthy } else { Vec::new() };
        wait(3 * MINUTE, "known", || unanswered(&leases[slow])).await;
        tokio::time::sleep(2 * every).await;
        case.lab.silent(|silent| silent.objects.clear());
        let late = case.one * needs - case.one / 2;
        case.lab.quirks.late.lock().unwrap().object = Some((ai(2), late));
        // Four asks, each after a poll and a wait of a minute at most.
        let until = Instant::now() + 5 * (MINUTE + every) + 2 * case.budget;
        let mut oldest = Duration::ZERO;
        let mut back = false;
        while Instant::now() < until && !back {
            for lease in &healthy {
                assert!(is_live(lease), "{:?}", lease.snapshot());
                oldest = oldest.max(lease.snapshot().updated.unwrap().elapsed());
            }
            tokio::time::sleep(TICK).await;
            back = is_live(&leases[slow]);
        }
        assert_eq!(back, found, "{every:?} {needs} {polled}");
        assert!(oldest <= every + case.one + TICK, "{every:?} {oldest:?}");
        drop(leases);
        case.lab.stop().await;
    }
}

/// A point of a device that answers everything after more than one timeout,
/// taken for a silent object as its answers were lost, though it answers as
/// the others do. Its polls fill the interval, so there is no room for an
/// ask as long as it needs; each fourth has it all the same.
#[tokio::test(start_paused = true)]
async fn a_point_of_a_slow_device_is_found_where_its_polls_leave_no_room() {
    let case = Case::start(3, polling(), REQUESTS[2]).await;
    let late = slow(case.one);
    case.lab.quirks.late.lock().unwrap().all = late;
    case.lab.silent(|silent| silent.objects = vec![ai(2)]);
    let leases = case.watch(3);
    let others = [&leases[0], &leases[2]];
    // The request for all three is lost with the one, and its probe comes too
    // late: silent, the device is found by the first probe with every attempt.
    wait(6 * MINUTE, "known", || {
        unanswered(&leases[1]) && others.into_iter().all(is_live)
    })
    .await;
    // The polls that waited for it go first.
    tokio::time::sleep(EVERY + late).await;
    case.lab.silent(|silent| silent.objects.clear());
    // Four asks, each after a wait of a minute at most and a poll.
    let within = 4 * (MINUTE + EVERY + late + 2 * case.one) + 2 * late;
    let from = Instant::now();
    let mut oldest = Duration::ZERO;
    while !is_live(&leases[1]) {
        assert!(from.elapsed() <= within, "not found");
        for lease in others {
            assert!(is_live(lease), "{:?}", lease.snapshot());
            oldest = oldest.max(lease.snapshot().updated.unwrap().elapsed());
        }
        tokio::time::sleep(TICK).await;
    }
    // The one ask with two attempts, and the poll after it.
    assert!(oldest <= 2 * case.one + late + TICK, "{oldest:?}");
    drop(leases);
    case.lab.stop().await;
}

/// The asks of an object that never answers, on a device whose polls take
/// most of the interval: once each, however often the device's own answers
/// needed, as the other points wait for them, and twice each fourth time.
#[tokio::test(start_paused = true)]
async fn a_silent_object_takes_little_of_a_slow_devices_time() {
    let case = Case::start(3, polling(), REQUESTS[2]).await;
    let late = slow(case.one);
    case.lab.quirks.late.lock().unwrap().all = late;
    case.lab.silent(|silent| silent.objects = vec![ai(2)]);
    let leases = case.watch(3);
    wait(6 * MINUTE, "known", || unanswered(&leases[1])).await;
    // A wait of a minute at most from here on.
    tokio::time::sleep(5 * MINUTE).await;
    let from = Instant::now();
    tokio::time::sleep(30 * MINUTE).await;
    // The frames of each ask.
    let mut asks: Vec<usize> = Vec::new();
    let mut last = None;
    for lost in case.lab.lost(from) {
        match last.replace(lost.at) {
            Some(before) if lost.at - before == case.one => *asks.last_mut().unwrap() += 1,
            _ => asks.push(1),
        }
    }
    assert!(asks.len() >= 20, "{asks:?}");
    let longer = |four: &[usize]| four.iter().filter(|frames| **frames == 2).count();
    assert!(asks.iter().all(|frames| *frames <= 2), "{asks:?}");
    assert!(asks.windows(4).all(|four| longer(four) == 1), "{asks:?}");
    drop(leases);
    case.lab.stop().await;
}

/// One answer that came late, and the next in time: a silent object is asked
/// as before, once and each fourth time as often as fits before the next
/// poll, and so is the device probed once it is silent.
#[tokio::test(start_paused = true)]
async fn one_busy_moment_makes_no_later_ask_longer() {
    let case = Case::start(3, polling(), REQUESTS[2]).await;
    let leases = case.watch(3);
    tokio::time::sleep(EVERY / 2).await;
    case.lab.silent(|silent| silent.objects = vec![ai(2)]);
    wait(2 * MINUTE, "known", || unanswered(&leases[1])).await;
    // Twice, one poll is answered at its second attempt.
    for _ in 0..2 {
        tokio::time::sleep(EVERY).await;
        case.lab.quirks.late.lock().unwrap().all = slow(case.one);
        let from = Instant::now();
        let slowed = || case.lab.sent(RPM, from) >= 2;
        wait(2 * MINUTE, "a poll sent twice", slowed).await;
        tokio::time::sleep(case.one / 2 + TICK).await;
        case.lab.quirks.late.lock().unwrap().all = Duration::ZERO;
        // From the first poll that is answered in time.
        tokio::time::sleep(3 * EVERY).await;
        let from = Instant::now();
        tokio::time::sleep(10 * MINUTE).await;
        let (asks, frames) = asks_between(&case, &case.polls(from));
        assert!(
            asks >= 8 && frames <= asks + asks.div_ceil(4),
            "{asks} {frames}"
        );
    }
    case.lab.quirks.muted.store(true, Ordering::Relaxed);
    let from = Instant::now();
    wait(MINUTE, "silent", || leases.iter().all(is_unreachable)).await;
    let polled = usize::from(case.lab.sent(RPM, from) > 0) * 4;
    assert_eq!(case.sent(from), polled + 1, "one probe, sent once");
    drop(leases);
    case.lab.stop().await;
}

/// The renewals of a device's subscriptions wait for an ask of a silent
/// object that has the device's gate, the longest of which take the whole
/// budget with nothing polled: none runs past its lifetime.
#[tokio::test(start_paused = true)]
async fn an_ask_of_a_silent_object_holds_up_no_renewal_for_long() {
    let options = WatchOptions::default();
    let lifetime = options.lifetime.duration();
    let case = Case::start(6, options, REQUESTS[2]).await;
    case.lab.silent(|silent| silent.objects = vec![ai(2)]);
    let leases = case.watch(6);
    let healthy: Vec<&Lease> = [0, 2, 3, 4, 5].iter().map(|n| &leases[*n]).collect();
    wait(5 * MINUTE, "known", || {
        unanswered(&leases[1]) && healthy.iter().all(|lease| is_live(lease))
    })
    .await;
    let until = Instant::now() + 3 * HOUR;
    let from = Instant::now();
    while Instant::now() < until {
        // Each holds a subscription with time left on the device.
        assert_eq!(case.lab.table().await.len(), healthy.len());
        for lease in &healthy {
            assert_eq!(lease.snapshot().source, Some(Source::Cov));
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
    let lost = case.lab.lost(from);
    let budgets = lost
        .windows(4)
        .filter(|w| w[3].at - w[0].at == 3 * case.one);
    assert!(budgets.count() > 20, "whole budgets went to it");
    let renewed = case.lab.sent(SUBSCRIBE_COV, from);
    let most =
        healthy.len() * usize::try_from(3 * HOUR.as_secs() / (lifetime.as_secs() / 2)).unwrap();
    assert!(renewed > 0 && renewed <= most, "{renewed}");
    drop(leases);
    settle().await;
    case.lab.stop().await;
}

/// A link that refuses to send as an ask of the gap is due: the ask waits
/// for the next interval, not for the next turn of the scheduler, and goes
/// once the link sends again. For the question which instance the device
/// is and a property that never answered, of points that are subscribed, so
/// that nothing else is due.
#[tokio::test(start_paused = true)]
async fn an_ask_the_link_refuses_is_tried_once_an_interval() {
    for property in [false, true] {
        let options = WatchOptions {
            check_every: property.then_some(Duration::from_secs(1800)),
            ..WatchOptions::default()
        };
        let case = Case::start(3, options, REQUESTS[1]).await;
        let flags = PropertyIdentifier::STATUS_FLAGS;
        if !property {
            case.lab.silent(|silent| silent.wildcard = true);
            case.lab.strange().await;
        }
        let leases = case.watch(3);
        wait(MINUTE, "started", || all_live(&leases)).await;
        let from = Instant::now();
        case.lab.silent(|silent| {
            silent.property = property.then_some((ai(2), flags));
        });
        // Left out at the start, or by the first check.
        if property {
            wait(HOUR, "left out", || !case.lab.lost(from).is_empty()).await;
            tokio::time::sleep(MINUTE).await;
        }
        tokio::time::sleep(HOUR - 3 * MINUTE).await;
        let quirks = &case.lab.quirks;
        quirks.unsent_reads.store(true, Ordering::Relaxed);
        stop_after(&case, 500);
        tokio::time::sleep(12 * MINUTE).await;
        let unsent = quirks.unsent.load(Ordering::Relaxed);
        assert!((1..=70).contains(&unsent), "{property} {unsent}");
        case.lab.silent(|silent| {
            silent.wildcard = false;
            silent.property = None;
        });
        let from = Instant::now();
        quirks.unsent_reads.store(false, Ordering::Relaxed);
        wait(MINUTE + EVERY, "asked", || case.lab.sent(RP, from) == 1).await;
        tokio::time::sleep(10 * MINUTE).await;
        assert_eq!(case.lab.sent(RP, from), 1, "once");
        drop(leases);
        settle().await;
        case.lab.stop().await;
    }
}

/// A device that answers the probe after a lost poll, and so many asks after
/// it, and is gone then: no point is taken for a silent object, all are
/// unreachable together, and all are back at once with the device. The same
/// as it dies while a watch starts, and while a point is asked alone after
/// its renewal failed.
async fn a_device_that_dies_after_its_probe_makes_no_point_silent(requests: Requests) {
    for answered in 1..=4 {
        for started in [true, false] {
            for rpm in [true, false] {
                let case = Case::start(3, polling(), requests).await;
                case.lab.quirks.refuse_rpm.store(!rpm, Ordering::Relaxed);
                // The reads of a client that knows it, if it takes no
                // ReadPropertyMultiple.
                let first = case.watch(1);
                tokio::time::sleep(EVERY / 2).await;
                if !started {
                    drop(first);
                    tokio::time::sleep(MINUTE).await;
                }
                let leases = if started { case.watch(3) } else { Vec::new() };
                tokio::time::sleep(EVERY / 5).await;
                let from = Instant::now();
                case.lab.silent(|silent| {
                    silent.next = usize::from(requests.1) + 1;
                    silent.then = [vec![false; answered], vec![true; 10_000]].concat().into();
                });
                let leases = if started { leases } else { case.watch(3) };
                let within = EVERY + 2 * case.budget + 8 * case.one;
                let mut seen = Vec::new();
                while from.elapsed() < within + 5 * MINUTE {
                    seen.extend(leases.iter().filter(|l| unanswered(l)).map(Lease::point));
                    tokio::time::sleep(TICK).await;
                }
                let what = format!("{requests:?} {answered} {started} {rpm}");
                assert!(seen.is_empty(), "{what}: {:?}", seen.first());
                assert!(leases.iter().all(is_unreachable), "{what}");
                case.lab.silent(|silent| silent.then.clear());
                let within = MINUTE + 2 * case.one + 2 * TICK;
                wait(within, "back", || all_live(&leases)).await;
                drop(leases);
                settle().await;
                case.lab.stop().await;
            }
        }
    }
}

by_case!(
    a_device_that_dies_after_its_probe_makes_no_point_silent in REQUESTS:
    the_labs, three_seconds, defaults, three_seconds_routed, defaults_routed,
);

/// A device that dies between a poll it answered and the ask of a point
/// whose renewal failed: that point is no silent object either.
#[tokio::test(start_paused = true)]
async fn a_device_that_dies_before_a_point_is_asked_alone_makes_it_no_silent_one() {
    for requests in REQUESTS {
        let case = Case::start(3, WatchOptions::default(), requests).await;
        // One is polled, so that a poll shows the device there.
        case.lab.quirks.full_cov.store(1, Ordering::Relaxed);
        let leases = case.watch(3);
        wait(MINUTE, "started", || all_live(&leases)).await;
        let quirks = &case.lab.quirks;
        let renewals = u8::try_from(2 * (usize::from(requests.1) + 1)).unwrap();
        quirks.swallow_cov.store(renewals, Ordering::Relaxed);
        let lapsed = |lease: &Lease| matches!(lease.snapshot().why, Some(Why::Lapsed(_)));
        wait(6 * MINUTE, "a renewal failed", || leases.iter().any(lapsed)).await;
        // The poll that is due goes, and the ask after it is lost.
        let from = Instant::now();
        case.lab.silent(|silent| {
            silent.then = [vec![false], vec![true; 10_000]].concat().into();
        });
        while from.elapsed() < 5 * MINUTE {
            assert!(!leases.iter().any(unanswered), "{requests:?}");
            tokio::time::sleep(TICK).await;
        }
        assert!(leases.iter().any(is_unreachable));
        case.lab.silent(|silent| silent.then.clear());
        quirks.swallow_cov.store(0, Ordering::Relaxed);
        wait(MINUTE + EVERY, "back", || all_live(&leases)).await;
        drop(leases);
        settle().await;
        case.lab.stop().await;
    }
}

/// The client forgets the only way to a device that is polled: the hub goes
/// on asking there. Its point keeps its interval, and one that starts then
/// is read, whatever becomes of missing devices. Silent, both are unreachable
/// for that, and not missing; and they are read again once it answers.
#[tokio::test(start_paused = true)]
async fn a_way_that_goes_is_kept() {
    // It has AI 1 alone, and answers for that whatever it is asked.
    let point = |n| Point {
        device: Binding::At(routed_at()),
        ..object(ai(n))
    };
    let answered = |lease: &Lease| [Phase::Live, Phase::Failed].contains(&lease.snapshot().state);
    for missing in [MissingDevice::Poll, MissingDevice::Fail] {
        let options = WatchOptions {
            missing,
            ..polling()
        };
        let case = Case::start(2, options, REQUESTS[0]).await;
        case.lab.route().await;
        let lease = case.lab.hub.watch(point(1)).unwrap();
        wait(MINUTE, "read", || lease.snapshot().updated.is_some()).await;
        case.lab.client.low_level().clear_devices().await;
        let leases = [lease, case.lab.hub.watch(point(2)).unwrap()];
        settle().await;
        for _ in 0..600 {
            assert!(leases.iter().all(answered));
            // A poll has no value for the other.
            let old = leases[0].snapshot().updated.unwrap().elapsed();
            assert!(old <= EVERY + TICK, "{old:?}");
            tokio::time::sleep(TICK).await;
        }
        case.lab.silent(|silent| silent.next = usize::MAX);
        let silent = || leases.iter().all(is_unreachable);
        wait(MINUTE, "silent", silent).await;
        for _ in 0..600 {
            assert!(silent());
            tokio::time::sleep(TICK).await;
        }
        case.lab.silent(|silent| silent.next = 0);
        wait(MINUTE + EVERY, "read again", || leases.iter().all(answered)).await;
        drop(leases);
        settle().await;
        case.lab.stop().await;
    }
    // To a device no way was ever known to: as before.
    for (missing, state) in [
        (MissingDevice::Poll, Phase::Unreachable),
        (MissingDevice::Fail, Phase::Gone),
    ] {
        let options = WatchOptions {
            missing,
            ..WatchOptions::default()
        };
        let case = Case::start(1, options, REQUESTS[0]).await;
        let lease = case.lab.hub.watch(point(1)).unwrap();
        settle().await;
        let snapshot = lease.snapshot();
        assert_eq!((snapshot.state, snapshot.why), (state, Some(Why::Missing)));
        drop(lease);
        case.lab.stop().await;
    }
}

/// A device without ReadPropertyMultiple never answers for one of the
/// properties a first read asks for, and one answer for the watched one is
/// lost after that: the point has its value, and only the property that
/// went unanswered twice has none.
#[tokio::test(start_paused = true)]
async fn a_property_that_never_answers_is_not_charged_to_the_value() {
    for requests in REQUESTS {
        let case = Case::start(2, values(), requests).await;
        case.lab.quirks.refuse_rpm.store(true, Ordering::Relaxed);
        let first = case.watch(1);
        wait(EVERY, "it is known to refuse it", || all_live(&first)).await;
        let from = Instant::now();
        let flags = PropertyIdentifier::STATUS_FLAGS;
        case.lab.silent(|silent| {
            silent.property = Some((ai(2), flags));
            // Its value, the flags with every retry, the probe, and then the
            // value again, lost once.
            let tries = usize::from(requests.1) + 1;
            let lost = [vec![false; tries + 2], vec![true]].concat();
            silent.then = lost.into();
        });
        let leases = case.watch(2);
        let within = EVERY + case.budget + 8 * case.one;
        let has = |property| {
            let rows = leases[1].snapshot().rows;
            rows.iter()
                .any(|(p, value)| *p == property && value.is_ok())
        };
        let until = Instant::now() + within;
        while Instant::now() < until {
            assert!(!unanswered(&leases[1]), "{:?}", leases[1].snapshot());
            tokio::time::sleep(TICK).await;
        }
        assert!(is_live(&leases[1]), "{:?}", leases[1].snapshot());
        assert!(has(PropertyIdentifier::PRESENT_VALUE));
        assert!(!has(flags) && has(PropertyIdentifier::UNITS));
        assert!(case.lab.lost(from).len() > usize::from(requests.1) + 2);
        drop((first, leases));
        case.lab.stop().await;
    }
}

/// The client's link refuses the probe after a lost poll: that is no word
/// of the device's, so the device doesn't wait as a silent one does. Its
/// points, whose last request went unanswered, are unreachable until the
/// next poll, an interval after the last, reads them.
#[tokio::test(start_paused = true)]
async fn a_probe_the_link_refuses_makes_no_device_silent() {
    for requests in REQUESTS {
        let options = WatchOptions {
            poll_backoff: Backoff::fixed(10 * MINUTE),
            poll_every: 3 * EVERY,
            ..polling()
        };
        let case = Case::start(3, options, requests).await;
        let leases = case.watch(3);
        wait(EVERY, "started", || all_live(&leases)).await;
        // Its first poll has asked all there is to ask once.
        tokio::time::sleep(4 * EVERY).await;
        let from = Instant::now();
        let tries = usize::from(requests.1) + 1;
        case.lab.silent(|silent| silent.next = tries);
        let lost = || case.lab.lost(from).len() == tries;
        wait(4 * EVERY + case.budget, "a poll is lost", lost).await;
        case.lab.quirks.unsent_reads.store(true, Ordering::Relaxed);
        let within = case.one + TICK;
        wait(within, "unreachable", || leases.iter().all(is_unreachable)).await;
        assert_eq!(case.lab.quirks.unsent.load(Ordering::Relaxed), 1);
        case.lab.quirks.unsent_reads.store(false, Ordering::Relaxed);
        let polls = case.lab.sent(RPM, from);
        wait(3 * EVERY + TICK, "polled", || all_live(&leases)).await;
        assert_eq!(case.lab.sent(RPM, from), polls + 1);
        drop(leases);
        case.lab.stop().await;
    }
}

/// A second hub on the same client is no part of any of this: what one of
/// them counts of a silent object is its own.
#[tokio::test(start_paused = true)]
async fn two_hubs_on_a_slow_device_both_come_back() {
    let case = Case::start(3, polling(), (1, 3, Place::Local)).await;
    let other = Hub::new(case.lab.client.clone(), polling()).unwrap();
    case.lab.quirks.late.lock().unwrap().all = slow(case.one);
    let points = (1..=3).map(|n| (case.lab.object(ai(n)), PointOptions::default()));
    let mut leases = other.watch_all(points.collect()).unwrap();
    leases.extend(case.watch(3));
    wait(2 * MINUTE, "started", || all_live(&leases)).await;
    case.lab.quirks.muted.store(true, Ordering::Relaxed);
    wait(MINUTE, "silent", || leases.iter().all(is_unreachable)).await;
    case.lab.quirks.muted.store(false, Ordering::Relaxed);
    wait(MINUTE + EVERY, "back", || all_live(&leases)).await;
    drop(leases);
    assert!(other.shutdown(Duration::from_secs(30)).await);
    drop(other);
    case.lab.stop().await;
}
