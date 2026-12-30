//! The subscribed points of a silent device: unreachable with the others,
//! their subscriptions as they were, until a notification comes for one or
//! the device answers again, which has them read once and takes no new
//! subscription.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::primitives::PropertyValue;
use tokio::time::Instant;

use super::super::hub::{Lease, Phase, Reads, Source, WatchOptions};
use super::super::test_lab::{RPM, SUBSCRIBE_COV, ai, settle};
use super::super::{PointOptions, State, Update, Via, Why};
use super::{
    Case, EVERY, REQUESTS, TICK, is_live, is_unreachable, live, together, unanswered, wait,
};
use crate::watch::stream_tests::until;

const MINUTE: Duration = Duration::from_secs(60);

/// The longest wait of a silent device, and what its answers then take.
const BACK: Duration = Duration::from_secs(61);

/// The first `subscribed` points are, and the others polled, for two
/// properties each.
fn first(subscribed: usize, check_every: Option<Duration>) -> WatchOptions {
    WatchOptions {
        max_subscriptions: Some(subscribed),
        check_every,
        reads: Reads::value(),
        ..WatchOptions::default()
    }
}

/// All `inputs` points of `case`, the first `subscribed` of them so.
async fn watched(case: &Case, inputs: u32, subscribed: usize) -> Vec<Lease> {
    let leases = case.watch(inputs);
    let settled = || {
        leases.iter().enumerate().all(|(n, lease)| {
            let source = match n < subscribed {
                true => Source::Cov,
                false => Source::Poll,
            };
            is_live(lease) && lease.snapshot().source == Some(source)
        })
    };
    wait(MINUTE, "subscribed", settled).await;
    leases
}

fn renewed(leases: &[Lease]) -> u64 {
    leases.iter().map(|lease| lease.snapshot().renewals).sum()
}

/// The device answers no read from now on, though it takes subscriptions.
fn no_reads(case: &Case, on: bool) {
    case.lab.silent(|silent| silent.reads = on);
}

/// Its notifications are lost from now on, those that come with each renewal
/// too.
fn no_notifications(case: &Case, on: bool) {
    case.lab.quirks.drop_cov.store(on, Ordering::Relaxed);
}

async fn change(case: &Case, input: u32, value: f32) {
    let value = PropertyValue::Real(value);
    let server = &case.lab.server;
    server
        .set_present_value_local(&ai(input), value)
        .await
        .unwrap();
    settle().await;
}

/// A silent device with subscribed and polled points: all are unreachable
/// at one instant, however its checks go, and stay so past two lifetimes,
/// while the subscriptions are renewed. When it answers again all are live
/// by one poll, a subscribed point by the value it has now, though it
/// changed unreported, and no new subscription goes out, then or later.
#[tokio::test(start_paused = true)]
async fn subscribed_points_go_and_come_back_with_the_others() {
    for requests in REQUESTS {
        for (inputs, check_every) in [(5, None), (5, Some(MINUTE)), (3, Some(MINUTE))] {
            let case = Case::start(inputs, first(3, check_every), requests).await;
            let leases = watched(&case, inputs, 3).await;
            tokio::time::sleep(3 * EVERY).await;
            let from = Instant::now();
            let before = renewed(&leases);
            no_reads(&case, true);
            no_notifications(&case, true);
            wait(3 * MINUTE, "silent", || together(&leases)).await;
            let counts = |lease: &Lease| {
                let snapshot = lease.snapshot();
                (snapshot.checks, snapshot.check_failures, snapshot.silences)
            };
            let counted: Vec<_> = leases.iter().map(counts).collect();
            for (n, lease) in leases.iter().enumerate() {
                let snapshot = lease.snapshot();
                let why = snapshot.why;
                match n < 3 {
                    true => assert!(matches!(why, Some(Why::NoAnswer(_))), "{why:?}"),
                    false => assert_eq!(why, Some(Why::Capped), "the reason it had"),
                }
                let subscribed = snapshot.source == Some(Source::Cov);
                assert_eq!(subscribed, n < 3, "{:?}", snapshot.source);
            }
            change(&case, 2, 42.0).await;
            let until = Instant::now() + 11 * MINUTE;
            while Instant::now() < until {
                assert!(together(&leases));
                tokio::time::sleep(2 * TICK).await;
            }
            assert_eq!(leases.iter().map(counts).collect::<Vec<_>>(), counted);
            assert!(renewed(&leases) >= before + 6, "renewed all the while");

            no_reads(&case, false);
            let back = Instant::now();
            wait(BACK, "back", || leases.iter().all(is_live)).await;
            no_notifications(&case, false);
            assert_eq!(case.lab.sent(RPM, back), 1, "one poll for all of them");
            for (n, lease) in leases.iter().enumerate() {
                let snapshot = lease.snapshot();
                let (why, source, via) = match n < 3 {
                    true => (None, Source::Cov, Via::Check),
                    false => (Some(Why::Capped), Source::Poll, Via::Poll),
                };
                assert_eq!((snapshot.source, snapshot.via), (Some(source), Some(via)));
                assert_eq!(snapshot.why, why);
                if n < 3 {
                    assert_eq!(snapshot.note, None);
                }
            }
            let value = PropertyIdentifier::PRESENT_VALUE;
            let rows = leases[1].snapshot().rows;
            let read = rows.iter().find(|(property, _)| *property == value);
            let mut raw = bytes::BytesMut::new();
            bacnet_encoding::primitives::encode_app_real(&mut raw, 42.0);
            assert_eq!(read.unwrap().1, Ok(raw.freeze()), "the value it has now");
            // The change it didn't report isn't held against it.
            tokio::time::sleep(6 * MINUTE).await;
            assert!(leases.iter().all(is_live));
            assert!(leases.iter().all(|lease| lease.snapshot().silences == 0));
            let asked = case.lab.sent(SUBSCRIBE_COV, from) as u64;
            // The last may be answered just now.
            settle().await;
            tokio::time::sleep(TICK).await;
            assert_eq!(asked, renewed(&leases) - before, "renewals alone");
            drop(leases);
            settle().await;
            case.lab.stop().await;
        }
    }
}

/// A notification while the device is silent makes its own point live, and
/// no other; the probes unanswered after it leave it so, and as the device
/// answers again only the others are read.
#[tokio::test(start_paused = true)]
async fn a_notification_makes_one_point_live_while_the_device_is_silent() {
    for requests in REQUESTS {
        let case = Case::start(4, first(3, None), requests).await;
        let leases = watched(&case, 4, 3).await;
        no_reads(&case, true);
        wait(MINUTE, "silent", || together(&leases)).await;
        change(&case, 2, 42.0).await;
        no_notifications(&case, true);
        let at = Instant::now();
        let notified = leases[1].snapshot();
        assert_eq!(
            (notified.state, notified.why, notified.note),
            (Phase::Live, None, None)
        );
        let probes = case.sent(at);
        while at.elapsed() < 4 * MINUTE {
            assert!(is_live(&leases[1]));
            for other in [&leases[0], &leases[2], &leases[3]] {
                assert!(is_unreachable(other));
            }
            tokio::time::sleep(2 * TICK).await;
        }
        assert!(case.sent(at) >= probes + 3, "probed, and silent all along");
        no_reads(&case, false);
        wait(BACK, "back", || leases.iter().all(is_live)).await;
        tokio::time::sleep(EVERY).await;
        let snapshot = leases[1].snapshot();
        assert_eq!(snapshot.via, Some(Via::Notification), "not read");
        assert_eq!(snapshot.updated, notified.updated);
        assert_eq!(leases[0].snapshot().via, Some(Via::Check));

        // Silent again, it is unreachable again.
        no_reads(&case, true);
        wait(MINUTE, "silent", || together(&leases)).await;
        no_reads(&case, false);
        wait(BACK, "back", || leases.iter().all(is_live)).await;
        drop(leases);
        settle().await;
        case.lab.stop().await;
    }
}

/// What a watch's consumer is told: the subscribed point unreachable, with
/// the value it had, and then subscribed, with the value read. A lease's
/// samples say so too, once however many probes go unanswered.
#[tokio::test(start_paused = true)]
async fn a_watch_tells_of_a_subscribed_point_cut_off() {
    let case = Case::start(2, first(1, None), REQUESTS[0]).await;
    let polled = case.watch(2);
    let mut watch = case.lab.hub.stream([]).unwrap();
    let point = (case.lab.object(ai(1)), PointOptions::default());
    watch.control().add_with([point]).unwrap();
    let is = |state: State| move |update: &Update| update.state == state;
    let first = until(&mut watch, is(State::Subscribed)).await;
    settle().await;
    let mut samples = polled[0].samples();
    no_reads(&case, true);
    let gone = |update: &Update| matches!(update.state, State::Unreachable { .. });
    let cut = until(&mut watch, gone).await;
    let State::Unreachable { why } = &cut.state else {
        unreachable!()
    };
    assert!(matches!(why, Why::NoAnswer(_)), "{why:?}");
    assert_eq!((cut.updated, cut.via), (first.updated, first.via));
    assert_eq!(cut.value, first.value);
    tokio::time::sleep(2 * MINUTE).await;
    let failed = samples.try_next().expect("a sample");
    assert_eq!(failed.via, Via::Check);
    assert!(failed.values.is_err(), "{failed:?}");
    assert_eq!(samples.try_next(), None);
    no_reads(&case, false);
    let back = until(&mut watch, is(State::Subscribed)).await;
    assert_eq!((back.via, &back.error), (Some(Via::Check), &None));
    assert!(back.updated > cut.updated);
    let read = samples.try_next().expect("a sample");
    assert!(read.via == Via::Check && read.values.is_ok(), "{read:?}");
    drop((polled, watch));
    settle().await;
    case.lab.stop().await;
}

/// The device answers again, but one subscribed point's reads don't,
/// whether checks go or not: it stays unreachable, for that reason, and is
/// asked alone until it answers. That takes no new subscription either.
#[tokio::test(start_paused = true)]
async fn a_subscribed_point_silent_after_the_outage_is_asked_alone() {
    let value = PropertyIdentifier::PRESENT_VALUE;
    for requests in REQUESTS {
        for (inputs, check_every) in [(4, None), (3, Some(MINUTE))] {
            let case = Case::start(inputs, first(3, check_every), requests).await;
            let leases = watched(&case, inputs, 3).await;
            let (from, before) = (Instant::now(), renewed(&leases));
            no_reads(&case, true);
            no_notifications(&case, true);
            wait(3 * MINUTE, "silent", || together(&leases)).await;
            case.lab.silent(|silent| {
                silent.reads = false;
                silent.property = Some((ai(2), value));
            });
            let (second, others): (Vec<_>, Vec<_>) = leases
                .iter()
                .partition(|lease| lease.point().object == ai(2));
            wait(BACK + MINUTE, "the others", || {
                others.iter().all(|lease| is_live(lease))
            })
            .await;
            wait(3 * MINUTE, "alone", || unanswered(second[0])).await;
            let snapshot = second[0].snapshot();
            assert_eq!(snapshot.source, Some(Source::Cov), "{snapshot:?}");
            let alone = Instant::now();
            live(&others, 10 * MINUTE).await;
            assert!(unanswered(second[0]));
            assert!(case.lab.lost(alone).len() >= 8, "asked alone");
            case.lab.silent(|silent| silent.property = None);
            wait(BACK + EVERY, "all", || leases.iter().all(is_live)).await;
            let snapshot = second[0].snapshot();
            assert_eq!((snapshot.source, snapshot.why), (Some(Source::Cov), None));
            assert_eq!((snapshot.note, snapshot.silences), (None, 0));
            let asked = case.lab.sent(SUBSCRIBE_COV, from) as u64;
            assert_eq!(asked, renewed(&leases) - before, "renewals alone");
            drop((second, others));
            drop(leases);
            settle().await;
            case.lab.stop().await;
        }
    }
}

/// A subscription whose renewal fails while the device is silent is over:
/// its point is polled for that reason once the device answers, with the
/// others, and subscribes again as after any failed renewal. One that had
/// failed before the silence keeps the reason it had.
#[tokio::test(start_paused = true)]
async fn a_renewal_that_fails_in_the_silence_ends_its_subscription() {
    for requests in REQUESTS {
        let case = Case::start(4, first(3, None), requests).await;
        let leases = watched(&case, 4, 3).await;
        case.lab.quirks.muted.store(true, Ordering::Relaxed);
        wait(MINUTE, "silent", || together(&leases)).await;
        let lapsed = |lease: &Lease| matches!(lease.snapshot().why, Some(Why::Lapsed(_)));
        assert!(!leases.iter().any(lapsed));
        wait(6 * MINUTE, "lapsed", || leases[..3].iter().all(lapsed)).await;
        assert!(together(&leases));
        tokio::time::sleep(20 * MINUTE).await;
        assert!(together(&leases));
        assert!(leases[..3].iter().all(lapsed));

        let from = Instant::now();
        case.lab.quirks.muted.store(false, Ordering::Relaxed);
        // A probe may be out, and lost already.
        wait(case.one + BACK, "back", || leases.iter().all(is_live)).await;
        let subscribed = || {
            let source = |lease: &Lease| lease.snapshot().source == Some(Source::Cov);
            leases[..3].iter().all(source)
        };
        wait(6 * MINUTE, "subscribed again", subscribed).await;
        assert!(
            leases[..3]
                .iter()
                .all(|lease| lease.snapshot().why.is_none())
        );
        assert_eq!(case.lab.sent(SUBSCRIBE_COV, from), 3, "each once");
        drop(leases);
        settle().await;
        case.lab.stop().await;
    }
}

/// While the device is silent: a second lease of a subscribed point sees it
/// as it is, one that comes is unreachable at once and starts as the device
/// answers, one that goes is cancelled then, and the hub shuts down.
#[tokio::test(start_paused = true)]
async fn subscribed_points_come_and_go_while_the_device_is_silent() {
    for requests in REQUESTS {
        let case = Case::start(6, WatchOptions::default(), requests).await;
        let mut leases = watched(&case, 4, 4).await;
        case.lab.quirks.muted.store(true, Ordering::Relaxed);
        let from = Instant::now();
        // Its first read is what goes unanswered.
        let more = |input: u32| {
            let point = (case.lab.object(ai(input)), PointOptions::default());
            case.lab.hub.watch_all(vec![point]).unwrap().remove(0)
        };
        leases.push(more(5));
        wait(MINUTE, "silent", || leases.iter().all(is_unreachable)).await;
        assert!(from.elapsed() < MINUTE, "before any renewal");
        let again = more(1);
        assert_eq!(again.snapshot().seq, leases[0].snapshot().seq);
        assert!(is_unreachable(&again));
        leases.push(more(6));
        tokio::time::sleep(TICK).await;
        assert!(leases.iter().all(is_unreachable));
        let gone = Instant::now();
        drop(leases.remove(1));
        case.lab.quirks.muted.store(false, Ordering::Relaxed);
        let subscribed = |lease: &Lease| {
            let snapshot = lease.snapshot();
            is_live(lease) && snapshot.source == Some(Source::Cov)
        };
        wait(2 * MINUTE, "back", || leases.iter().all(subscribed)).await;
        // AI 2's cancel, and the subscriptions of AI 5 and 6.
        let sent = case.lab.sent(SUBSCRIBE_COV, gone);
        assert_eq!(sent, 3, "{:?}", case.lab.services());
        assert_eq!(case.lab.hub.stats().cancelling, 0);

        // The hub's end, the device silent again.
        no_reads(&case, true);
        leases.push(more(2));
        wait(MINUTE, "silent", || leases.iter().all(is_unreachable)).await;
        assert!(case.lab.hub.shutdown(MINUTE).await);
        let stopped = |lease: &Lease| lease.snapshot().state == Phase::Stopped;
        assert!(leases.iter().all(stopped));
        drop((leases, again));
        case.lab.stop().await;
    }
}

/// One check read unanswered, the device there: the subscribed point stays
/// live, and only the count tells.
#[tokio::test(start_paused = true)]
async fn one_check_unanswered_changes_nothing() {
    for requests in REQUESTS {
        let case = Case::start(1, first(1, Some(MINUTE)), requests).await;
        let leases = watched(&case, 1, 1).await;
        let from = Instant::now();
        case.lab
            .silent(|silent| silent.next = usize::from(requests.1) + 1);
        live(&[&leases[0]], 5 * MINUTE).await;
        let snapshot = leases[0].snapshot();
        assert_eq!(snapshot.source, Some(Source::Cov), "{snapshot:?}");
        assert_eq!((snapshot.why, snapshot.note), (None, None));
        assert!(snapshot.check_failures <= 1 && snapshot.checks >= 3);
        let lost = case.lab.lost(from);
        assert_eq!(lost.len(), usize::from(requests.1) + 1, "{lost:?}");
        drop(leases);
        settle().await;
        case.lab.stop().await;
    }
}

/// A hub that only subscribes, to 16 points of a device that goes silent.
/// The first check left unanswered has the device asked, and all of them are
/// unreachable together. Without checks before the renewals nothing notices
/// it till then: the first renewal is lost, and its point is unreachable. The
/// others wait for what the probes find, and are unreachable together, with
/// their subscriptions kept (#3241). That is so with all renewals due at once,
/// and with each at a time of its own, when the first is soon.
#[tokio::test(start_paused = true)]
async fn a_silent_device_with_only_subscribed_points_is_noticed() {
    let checks = [Some(MINUTE), None, Some(5 * MINUTE)];
    let placed = [REQUESTS[1], REQUESTS[3]].into_iter();
    let together = placed.flat_map(|r| checks.map(|c| (r, c, true)));
    let spread = [REQUESTS[1], REQUESTS[3]].map(|requests| (requests, None, false));
    for (requests, check_every, at_once) in together.chain(spread) {
        let options = WatchOptions {
            silent_after: 2,
            ..first(16, check_every)
        };
        assert_eq!(options.lifetime.secs(), 300);
        let case = Case::start(16, options, requests).await;
        if at_once {
            case.lab.client.limits().renew_together();
        }
        let from = Instant::now();
        let leases = watched(&case, 16, 16).await;
        case.lab.quirks.muted.store(true, Ordering::Relaxed);
        // When each point went.
        let mut gone: Vec<Duration> = Vec::new();
        while gone.len() < 16 {
            assert!(from.elapsed() < 5 * MINUTE, "{check_every:?}: {gone:?}");
            tokio::time::sleep(TICK).await;
            let now = leases.iter().filter(|lease| is_unreachable(lease)).count();
            gone.resize(now.max(gone.len()), from.elapsed());
        }
        let lapsed = |lease: &&Lease| matches!(lease.snapshot().why, Some(Why::Lapsed(_)));
        let lapsed = leases.iter().filter(lapsed).count();
        // The start and the looks take a second at most.
        let near = |at: Duration, secs: u64| at.as_secs().abs_diff(secs) <= 1;
        let (first, second, last) = (gone[0], gone[1], gone[15]);
        // The check read, or the renewals a minute before the lifetime ends,
        // or the 13th's, which is the first.
        let checked = check_every == Some(MINUTE);
        let lost = match (at_once, checked) {
            (false, _) => 8,
            (true, true) => 60,
            (true, false) => 240,
        };
        // Its timeout, a read of the point whose renewal was lost, and an ask
        // for each timeout.
        let read = if checked { 0 } else { 3 };
        assert!(
            near(last, lost + 3 + read + 2 * 3),
            "{check_every:?}: {gone:?}"
        );
        assert_eq!(second, last, "{check_every:?}: all at once");
        if checked {
            assert_eq!(first, last, "all at once");
        } else {
            assert!(near(first, lost + 3), "{check_every:?}: {gone:?}");
        }
        assert_eq!(lapsed, usize::from(!checked), "{check_every:?}");
        drop(leases);
        settle().await;
        case.lab.stop().await;
    }
}

/// A device that ignores the question which instance it is, not known for
/// that yet, counts as silent as a polled object of it dies: the only one
/// polled, or the one that the probe after the question went to as well.
/// The next probe that goes to a point asks for another, so all of them,
/// unreachable with it, are live again: after one wait, or after a second
/// where the last probe went to a point, as the next is the question then.
#[tokio::test(start_paused = true)]
async fn an_object_that_dies_costs_the_others_a_wait_or_two() {
    for requests in REQUESTS {
        for (subscribed, silent_after, dies, second) in [(3, 1, 4, false), (0, 2, 1, true)] {
            let options = WatchOptions {
                silent_after,
                subscribe: subscribed > 0,
                ..first(subscribed.max(1), None)
            };
            let case = Case::start(4, options, requests).await;
            let leases = watched(&case, 4, subscribed).await;
            case.lab.silent(|silent| {
                silent.wildcard = true;
                silent.objects.push(ai(dies));
            });
            wait(MINUTE, "silent", || together(&leases)).await;
            let mut others: Vec<_> = leases.iter().collect();
            let dead = others.remove(dies as usize - 1);
            // The wait, the first poll, lost for the same object, and each
            // point of it asked alone. Behind a router the wait counts from
            // the question that the device's answer to the search for it
            // brought up, in vain.
            let waits = match case.is_routed() {
                true => case
                    .waits(EVERY)
                    .max(case.budget + case.waits(Duration::ZERO)),
                false => EVERY,
            };
            let second = if second {
                case.waits(2 * EVERY)
            } else {
                Duration::ZERO
            };
            let within = waits + second + case.budget + 5 * case.one + 2 * TICK;
            wait(within, "the others", || {
                others.iter().all(|lease| is_live(lease))
            })
            .await;
            live(&others, 10 * MINUTE).await;
            assert!(unanswered(dead));
            drop(leases);
            settle().await;
            case.lab.stop().await;
        }
    }
}
