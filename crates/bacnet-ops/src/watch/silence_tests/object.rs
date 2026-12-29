//! One object that never answers, on a device that answers for the rest:
//! its point alone is unreachable, and it is asked alone.

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_client::client::outcome::Origin;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::primitives::PropertyValue;
use tokio::time::Instant;

use super::super::Why;
use super::super::hub::{Lease, Phase, Source, WatchOptions};
use super::super::test_cases::by_case;
use super::super::test_lab::{RP, RPM, SUBSCRIBE_COV, ai, settle};
use super::starts::holds;
use super::{
    Case, EVERY, LONG, REQUESTS, Requests, TICK, asks_between, is_live, is_unreachable, live,
    polling, unanswered, values, wait,
};

const HOUR: Duration = Duration::from_secs(3600);

/// Three points polled for an hour, one of them silent from some moment on:
/// the others stay live and keep their interval after the one poll that
/// finds it, which is late by the budget of the poll itself, and one
/// timeout for the point alone by each service. The silent one alone is
/// unreachable, for [`Why::Unanswered`], and asked by one ReadProperty after
/// a poll, less and less often. Every extra ask is the hub's own poll as the
/// records have it, sent once, and charged to the hub.
async fn a_silent_object_leaves_the_others_live_and_on_time(requests: Requests) {
    for rpm in [true, false] {
        let mut case = Case::start(3, polling(), requests).await;
        case.lab.quirks.refuse_rpm.store(!rpm, Ordering::Relaxed);
        let leases = case.watch(3);
        tokio::time::sleep(Duration::from_secs(60)).await;
        let healthy = [&leases[0], &leases[2]];
        let count = |case: &Case, from| case.sent(from);
        // One poll of all three points, as many as the hour's have.
        let from = Instant::now();
        tokio::time::sleep(EVERY).await;
        let normal = count(&case, from);
        case.reads();

        case.lab.silent(|silent| silent.objects = vec![ai(2)]);
        let within = EVERY + case.budget + 3 * case.one;
        let found = live(&healthy, within).await;
        assert!(unanswered(&leases[1]), "{:?}", leases[1].snapshot());
        let late = case.budget + 2 * case.one + EVERY + TICK;
        assert!(found <= late, "{requests:?} {found:?}");
        // The records of what found it.
        let lost: Vec<_> = case.reads().into_iter().filter(|r| r.timed_out).collect();
        let (own, retries) = case.in_full();
        assert!(lost.len() > own, "{lost:?}");
        let (polls, asks) = lost.split_at(own);
        let own = polls.iter().all(|read| read.retries == retries);
        assert!(own, "the poll's own request: {polls:?}");
        for read in asks {
            assert_eq!((read.retries, read.origin), (0, Origin::WatchPoll));
        }

        // An hour of polls, each on time; a quarter by ReadProperty.
        let run = if rpm { HOUR } else { HOUR / 4 };
        tokio::time::sleep(EVERY).await;
        let from = Instant::now();
        let charged = case.lab.hub.inner.account.requests();
        let oldest = live(&healthy, run).await;
        assert!(unanswered(&leases[1]), "{:?}", leases[1].snapshot());
        // Asked after 10, 20 and 40 s, and then once a minute, each
        // fourth twice at 6 s: 60 asks an hour, in 75 frames at most.
        let minutes = usize::try_from(run.as_secs() / 60).unwrap();
        let twice = requests.0 == 6;
        let polls = match rpm {
            true => case.polls(from),
            false => case.polls_by_rp(from),
        };
        let (asks, frames) = asks_between(&case, &polls);
        assert!(asks.abs_diff(minutes) <= 2, "{asks}");
        let repeats = if twice { asks.div_ceil(4) } else { 0 };
        assert!(frames <= asks + repeats, "{asks} {frames}");
        // Only the poll after a fourth ask is later than its interval.
        let late = if twice { case.one } else { Duration::ZERO };
        assert!(
            oldest <= EVERY + late + TICK,
            "{requests:?} {rpm} {oldest:?}"
        );
        let lost = case.lab.lost(from);
        let most = minutes + 2 + if twice { minutes / 4 + 1 } else { 0 };
        assert!(
            lost.len() + 2 >= minutes && lost.len() <= most,
            "{}",
            lost.len()
        );
        assert!(lost.iter().all(|l| l.service == RP && l.objects == [ai(2)]));
        let sent = case.sent(from);
        let most = 6 * minutes * (normal + 1);
        assert!(sent <= most, "{sent} requests, at most {most}");
        let charged = case.lab.hub.inner.account.requests() - charged;
        // Charged once for a request, however often it was sent.
        let reads = case.reads();
        let repeats: usize = reads.iter().map(|read| usize::from(read.retries)).sum();
        assert_eq!(charged as usize, sent - repeats, "all the hub's");
        for read in &reads {
            assert_eq!(read.origin, Origin::WatchPoll);
            let most = u8::from(twice && read.timed_out);
            assert!(read.retries <= most, "{read:?}");
        }
        let asks = reads.iter().filter(|read| read.timed_out).count();
        assert!(repeats <= asks.div_ceil(4), "{repeats} {asks}");
        drop(leases);
        case.lab.stop().await;
    }
}

by_case!(
    a_silent_object_leaves_the_others_live_and_on_time in REQUESTS:
    the_labs, three_seconds, defaults, three_seconds_routed, defaults_routed,
);

/// A point whose object never answered, not even its first read: the same,
/// from its start, whether or not the hub subscribes. It isn't asked to
/// subscribe while it is silent, and starts again, reading and subscribing,
/// once it answers.
#[tokio::test(start_paused = true)]
async fn a_silent_object_starts_again_once_it_answers() {
    for requests in REQUESTS {
        for subscribe in [true, false] {
            let options = WatchOptions {
                subscribe,
                ..WatchOptions::default()
            };
            let mut case = Case::start(3, options, requests).await;
            case.lab.silent(|silent| silent.objects = vec![ai(2)]);
            let leases = case.watch(3);
            let within = 2 * (case.budget + 2 * case.one) + EVERY;
            wait(within, "all started", || {
                unanswered(&leases[1]) && is_live(&leases[0]) && is_live(&leases[2])
            })
            .await;
            let from = Instant::now();
            // Past the 300 s after which a point is subscribed again.
            live(&[&leases[0], &leases[2]], 3 * EVERY).await;
            tokio::time::sleep(Duration::from_secs(900)).await;
            assert!(unanswered(&leases[1]), "{:?}", leases[1].snapshot());
            let lost = case.lab.lost(from);
            assert!(lost.iter().all(|l| l.service == RP), "{lost:?}");

            case.reads();
            case.lab.silent(|silent| silent.objects.clear());
            let wanted = match subscribe {
                true => Some(Source::Cov),
                false => Some(Source::Poll),
            };
            let back = wait(Duration::from_secs(62) + EVERY, "back", || {
                let snapshot = leases[1].snapshot();
                is_live(&leases[1]) && snapshot.source == wanted
            })
            .await;
            assert!(back <= Duration::from_secs(60) + EVERY + TICK, "{back:?}");
            assert_ne!(leases[1].snapshot().why, Some(Why::Unanswered));
            let firsts = case.reads().into_iter();
            let firsts = firsts.filter(|read| read.origin == Origin::Caller);
            let firsts: Vec<_> = firsts.collect();
            assert_eq!(firsts.len(), 1, "its first read, as any other: {firsts:?}");
            drop(leases);
            settle().await;
            case.lab.stop().await;
        }
    }
}

/// 20 of 60 points are silent, one in each request for three of them, and the
/// last. No more starts go unanswered between two polls than are over before
/// the next, one at least. Once all are known, and each has had its early
/// second try, no healthy point waits longer than its interval and one
/// timeout, each poll is as large as one of the healthy points alone, and one
/// silent point is asked after it, each in turn.
async fn many_silent_objects_are_asked_one_after_each_poll(requests: Requests) {
    let case = Case::start(60, polling(), requests).await;
    let silent: BTreeSet<u32> = (1..=60).filter(|n| n % 3 == 0).collect();
    case.lab
        .silent(|s| s.objects = silent.iter().map(|n| ai(*n)).collect());
    let leases = case.watch(60);
    let is_silent = |n: usize| silent.contains(&(u32::try_from(n).unwrap() + 1));
    let found = wait(HOUR, "all known", || {
        leases
            .iter()
            .enumerate()
            .all(|(n, lease)| match is_silent(n) {
                true => unanswered(lease),
                false => is_live(lease),
            })
    })
    .await;
    // The first three reads in full, and so the probe after them, which goes
    // to the last point; and then each start once: those of 19 more requests,
    // and twice each silent point alone. Each holds up the next until the poll
    // after it at most, and those found silent are asked again between the
    // last twenty.
    let each = holds(case.one, EVERY);
    let probed = case.first() + case.budget;
    let most = probed + 39 * each + 20 * each.max(2 * case.one) + EVERY;
    assert!(found <= most + TICK, "{requests:?} {found:?}");
    let polls = leases[0].snapshot().polls;
    let fit = EVERY.as_nanos() / case.one.as_nanos();
    let fewest = 40 / u64::try_from(fit).unwrap().max(1) - 1;
    assert!(polls >= fewest, "polls between lost starts: {polls}");

    // Of 20 found close together, each interval has room for a few.
    tokio::time::sleep(20 * EVERY).await;
    let from = Instant::now();
    let healthy: Vec<&Lease> = (0..60)
        .filter(|n| !is_silent(*n))
        .map(|n| &leases[n])
        .collect();
    let oldest = live(&healthy, HOUR / 2).await;
    assert!(oldest <= EVERY + case.one + TICK, "{oldest:?}");
    let lost = case.lab.lost(from);
    let polls = case.polls(from);
    // One between two polls, and two frames of it at 6 s for a fourth.
    let (asks, frames) = asks_between(&case, &polls);
    assert!(asks <= polls.len(), "{asks}");
    let fourths = silent.len() * asks.div_ceil(silent.len()).div_ceil(4);
    let repeats = if requests.0 == 6 { fourths } else { 0 };
    assert!(frames <= asks + repeats, "{asks} {frames}");
    assert!(lost.iter().all(|l| l.service == RP && l.objects.len() == 1));
    let asked: BTreeSet<u32> = lost
        .iter()
        .map(|l| l.objects[0].instance_number())
        .collect();
    assert_eq!(asked, silent, "each in turn");
    // 40 points of 9 properties each, 3 points in a request.
    let read = case.sent(from) - lost.len();
    assert!(read <= polls.len() * 14, "{read} in {} polls", polls.len());
    drop(leases);
    case.lab.stop().await;
}

by_case!(
    many_silent_objects_are_asked_one_after_each_poll in REQUESTS:
    the_labs, three_seconds, defaults, three_seconds_routed, defaults_routed,
);

/// A subscribed point that notifies, whose reads alone go unanswered: it
/// stays subscribed, each check that failed counted and told, no more often
/// than the check interval, and asked alone. Once one is answered the checks
/// ride in the polls again, and no new subscription went out.
#[tokio::test(start_paused = true)]
async fn a_subscribed_point_stays_so_while_its_checks_go_unanswered() {
    let check = Duration::from_secs(30);
    for requests in REQUESTS {
        let options = WatchOptions {
            check_every: Some(check),
            ..WatchOptions::default()
        };
        let case = Case::start(3, options, requests).await;
        let leases = case.watch(3);
        wait(EVERY, "subscribed", || leases.iter().all(is_live)).await;
        let renewed = || leases.iter().map(|l| l.snapshot().renewals).sum::<u64>();
        let value = PropertyIdentifier::PRESENT_VALUE;
        case.lab
            .silent(|silent| silent.property = Some((ai(2), value)));
        let from = Instant::now();
        let before = renewed();
        live(&[&leases[1]], HOUR / 4).await;
        let snapshot = leases[1].snapshot();
        assert_eq!(snapshot.source, Some(Source::Cov), "{snapshot:?}");
        assert_eq!((snapshot.why, snapshot.checks), (None, 0));
        // The first check, then each no more often than the interval, and
        // no more often than the longest backoff.
        let failed = snapshot.check_failures;
        assert!((14..=30).contains(&failed), "{failed}");
        for other in [&leases[0], &leases[2]] {
            assert_eq!(other.snapshot().check_failures, 0);
            assert!(other.snapshot().checks >= 26, "{:?}", other.snapshot());
        }
        let notified = snapshot.notifications;
        case.lab
            .server
            .set_present_value_local(&ai(2), PropertyValue::Real(42.0))
            .await
            .unwrap();
        settle().await;
        let now = leases[1].snapshot().notifications;
        assert_eq!(now, notified + 1, "still notified");

        case.lab.silent(|silent| silent.property = None);
        let answered = || leases[1].snapshot().checks > 0;
        wait(
            Duration::from_secs(60) + EVERY + case.one,
            "a check",
            answered,
        )
        .await;
        let back = Instant::now();
        tokio::time::sleep(4 * check).await;
        assert!(leases[1].snapshot().checks >= 4, "with the others");
        assert_eq!(case.lab.sent(RP, back), 0, "none alone");
        assert_eq!(leases[1].snapshot().check_failures, failed);
        let asked = case.lab.sent(SUBSCRIBE_COV, from) as u64;
        assert_eq!(asked, renewed() - before, "renewals alone");
        drop(leases);
        settle().await;
        case.lab.stop().await;
    }
}

/// A point whose renewal went unanswered is asked alone before it joins a
/// poll: its silent object costs the others nothing, and it is unreachable
/// for that until it answers, when it is subscribed again.
#[tokio::test(start_paused = true)]
async fn a_point_whose_renewal_failed_is_asked_alone_first() {
    for requests in REQUESTS {
        let case = Case::start(3, WatchOptions::default(), requests).await;
        let leases = case.watch(3);
        // The others polled, so their polls would carry it.
        wait(EVERY, "subscribed", || leases.iter().all(is_live)).await;
        case.lab.silent(|silent| silent.objects = vec![ai(2)]);
        let from = Instant::now();
        let ended = || matches!(leases[1].snapshot().why, Some(Why::Lapsed(_)));
        wait(Duration::from_secs(300), "its renewal failed", ended).await;
        wait(EVERY + 2 * case.one, "known", || unanswered(&leases[1])).await;
        let polled = case.lab.lost(from);
        assert!(!polled.iter().any(|lost| lost.service == RPM), "{polled:?}");
        case.lab.silent(|silent| silent.objects.clear());
        wait(Duration::from_secs(62) + EVERY, "subscribed again", || {
            is_live(&leases[1]) && leases[1].snapshot().source == Some(Source::Cov)
        })
        .await;
        drop(leases);
        settle().await;
        case.lab.stop().await;
    }
}

/// One property that never answers, of an object whose value does: the point
/// stays live without that property, which is left out of the reads for an
/// hour, asked for alone then, and read again once it answers.
async fn a_silent_property_has_no_value_for_an_hour(requests: Requests) {
    let case = Case::start(3, polling(), requests).await;
    let leases = case.watch(3);
    tokio::time::sleep(Duration::from_secs(5)).await;
    let flags = PropertyIdentifier::STATUS_FLAGS;
    case.lab
        .silent(|silent| silent.property = Some((ai(2), flags)));
    let all: Vec<&Lease> = leases.iter().collect();
    live(&all, 2 * EVERY + case.budget + 2 * case.one).await;
    let has = |lease: &Lease| {
        let rows = lease.snapshot().rows;
        rows.iter().any(|(p, value)| *p == flags && value.is_ok())
    };
    assert!(has(&leases[0]) && !has(&leases[1]), "{:?}", leases[1]);
    let from = Instant::now();
    let oldest = live(&all, HOUR - Duration::from_secs(120)).await;
    assert!(oldest <= EVERY + TICK, "{oldest:?}");
    assert_eq!(case.lab.lost(from), [], "left out");
    // Asked alone once the hour is over, and still silent.
    live(&all, Duration::from_secs(180)).await;
    let lost = case.lab.lost(from);
    assert_eq!(lost.len(), 1, "{lost:?}");
    assert_eq!(lost[0].service, RP);
    case.lab.silent(|silent| silent.property = None);
    live(&all, HOUR + 2 * EVERY).await;
    assert!(has(&leases[1]), "{:?}", leases[1]);
    drop(leases);
    case.lab.stop().await;
}

by_case!(
    a_silent_property_has_no_value_for_an_hour in LONG:
    three_seconds, defaults, three_seconds_routed, defaults_routed,
);

/// One lost answer never makes a point silent, on a device read by
/// ReadProperty alone too: the row is asked once more after the probe.
#[tokio::test(start_paused = true)]
async fn one_lost_answer_makes_no_point_silent() {
    for rpm in [true, false] {
        let case = Case::start(3, polling(), REQUESTS[1]).await;
        case.lab.quirks.refuse_rpm.store(!rpm, Ordering::Relaxed);
        let leases = case.watch(3);
        tokio::time::sleep(Duration::from_secs(5)).await;
        let all: Vec<&Lease> = leases.iter().collect();
        for _ in 0..5 {
            case.lab.silent(|silent| silent.next = 1);
            let from = Instant::now();
            let oldest = live(&all, 3 * EVERY).await;
            assert!(oldest <= EVERY + case.one + TICK, "{oldest:?}");
            assert_eq!(case.lab.lost(from).len(), 1);
        }
        drop(leases);
        case.lab.stop().await;
    }
}

/// Five silent points beside three others when one poll meets them all: it
/// ends after four asks unanswered, the rows it didn't come to keep their
/// state, and go first in the next.
#[tokio::test(start_paused = true)]
async fn a_poll_ends_after_four_unanswered_asks() {
    for requests in REQUESTS {
        let case = Case::start(8, values(), requests).await;
        let leases = case.watch(8);
        tokio::time::sleep(EVERY * 3 / 2).await;
        case.lab
            .silent(|silent| silent.objects = (1..=5).map(ai).collect());
        let from = Instant::now();
        wait(EVERY + case.budget + 6 * case.one, "a poll's end", || {
            leases.iter().any(unanswered)
        })
        .await;
        // The poll's own request, then two points both ways.
        let lost = case.lab.lost(from).len();
        assert_eq!(
            lost,
            5 + usize::from(requests.1),
            "{:?}",
            case.lab.lost(from)
        );
        let states: Vec<bool> = leases.iter().map(unanswered).collect();
        assert_eq!(states[..5], [true, true, false, false, false]);
        assert!(leases[2..].iter().all(is_live), "kept");
        let silent = || leases[..5].iter().all(unanswered);
        wait(
            3 * (EVERY + case.budget + 6 * case.one),
            "all known",
            silent,
        )
        .await;
        assert!(leases[5..].iter().all(is_live));
        assert!(!leases[5..].iter().any(is_unreachable));
        assert_eq!(leases[7].snapshot().state, Phase::Live);
        drop(leases);
        case.lab.stop().await;
    }
}

/// The points a poll didn't come to go first in the next, before healthy
/// ones that were read: two more silent objects there don't keep them from
/// being read once more.
#[tokio::test(start_paused = true)]
async fn the_points_a_poll_missed_go_first_in_the_next() {
    for requests in REQUESTS {
        let case = Case::start(9, polling(), requests).await;
        let leases = case.watch(9);
        tokio::time::sleep(EVERY * 3 / 2).await;
        // Three points a request: the second request finds these two, and
        // the poll ends before 6 to 9.
        case.lab
            .silent(|silent| silent.objects = vec![ai(4), ai(5)]);
        let within = EVERY + case.budget + 6 * case.one;
        wait(within, "two known", || {
            unanswered(&leases[3]) && unanswered(&leases[4])
        })
        .await;
        case.lab
            .silent(|silent| silent.objects.extend([ai(1), ai(2)]));
        let from = Instant::now();
        wait(within, "two more known", || {
            unanswered(&leases[0]) && unanswered(&leases[1])
        })
        .await;
        for lease in &leases[5..] {
            let read = lease.snapshot().updated.unwrap();
            assert!(read >= from, "{requests:?} {}", lease.point());
        }
        drop(leases);
        case.lab.stop().await;
    }
}

/// Silent objects teach nothing of the size a device takes, however many
/// requests in a row they are why of.
#[tokio::test(start_paused = true)]
async fn silent_objects_leave_the_request_size() {
    for requests in REQUESTS {
        // 16 points a request, and two found in each poll: the first three
        // requests are all as large.
        let case = Case::start(40, values(), requests).await;
        let leases = case.watch(40);
        tokio::time::sleep(EVERY / 2).await;
        case.lab
            .silent(|silent| silent.objects = (1..=6).map(ai).collect());
        let within = 4 * (EVERY + case.budget + 6 * case.one);
        wait(within, "known", || leases[..6].iter().all(unanswered)).await;
        assert_eq!(case.lab.client.rpm_limit(&case.lab.at), None);
        drop(leases);
        case.lab.stop().await;
    }
}

/// A silent object is never asked to find out whether the device is there
/// while anything else may be: with fewer targets than probes, one of the
/// others is asked again.
#[tokio::test(start_paused = true)]
async fn a_silent_object_is_no_probe_of_a_device_that_answers() {
    for requests in REQUESTS {
        let options = WatchOptions {
            silent_after: 3,
            ..polling()
        };
        let case = Case::start(2, options, requests).await;
        case.lab.silent(|silent| silent.objects = vec![ai(2)]);
        let leases = case.watch(2);
        let asked = |after: Instant| {
            let lost = case.lab.lost(after);
            lost.iter().filter(|l| l.objects == [ai(2)]).count()
        };
        let within = 2 * (EVERY + case.budget + 2 * case.one);
        wait(within, "known", || unanswered(&leases[1])).await;
        // Its second ask, after which it waits longer than a poll.
        let known = Instant::now();
        wait(3 * EVERY, "asked again", || asked(known) == 1).await;
        tokio::time::sleep(case.one).await;
        let tries = usize::from(requests.1) + 1;
        let from = Instant::now();
        case.lab.silent(|silent| silent.next = tries + 3);
        let within = EVERY + case.budget + 3 * case.one + TICK;
        wait(within, "silent", || is_unreachable(&leases[0])).await;
        let lost = case.lab.lost(from);
        assert_eq!(lost.len(), tries + 3, "{lost:?}");
        assert_eq!(asked(from), 0, "{lost:?}");
        drop(leases);
        case.lab.stop().await;
    }
}

/// On a device read by ReadProperty alone, a property lost while the row is
/// asked again is asked once more, too: one loss mutes nothing.
#[tokio::test(start_paused = true)]
async fn one_lost_property_keeps_its_value() {
    let case = Case::start(3, polling(), REQUESTS[1]).await;
    case.lab.quirks.refuse_rpm.store(true, Ordering::Relaxed);
    let leases = case.watch(3);
    tokio::time::sleep(EVERY / 2).await;
    let flags = PropertyIdentifier::STATUS_FLAGS;
    let from = Instant::now();
    // The poll loses the name, and the row's own asks the flags, once each.
    for (n, property) in [PropertyIdentifier::OBJECT_NAME, flags].iter().enumerate() {
        case.lab
            .silent(|silent| silent.property = Some((ai(2), *property)));
        wait(2 * EVERY, "lost", || case.lab.lost(from).len() > n).await;
    }
    case.lab.silent(|silent| silent.property = None);
    let all: Vec<&Lease> = leases.iter().collect();
    live(&all, 3 * EVERY).await;
    assert_eq!(case.lab.lost(from).len(), 2);
    let rows = leases[1].snapshot().rows;
    assert!(
        rows.iter().any(|(p, value)| *p == flags && value.is_ok()),
        "{rows:?}"
    );
    drop(leases);
    case.lab.stop().await;
}
