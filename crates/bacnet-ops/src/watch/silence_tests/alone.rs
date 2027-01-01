//! What the hub asks alone, between two polls or while a device is silent:
//! when each ask goes, in whose turn, and that a failure of the client's own
//! says nothing of an object or of the device (#3188).

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_types::enums::PropertyIdentifier;
use tokio::time::Instant;

use super::super::hub::{Backoff, Fallback, Lease, Phase, Reads, WatchOptions};
use super::super::test_cases::by_case;
use super::super::test_lab::{Place, RP, ai, settle};
use super::{
    Case, EVERY, REQUESTS, Requests, TICK, is_live, is_unreachable, live, polling, unanswered,
    values, wait,
};

const HOUR: Duration = Duration::from_secs(3600);
const MINUTE: Duration = Duration::from_secs(60);
const FLAGS: PropertyIdentifier = PropertyIdentifier::STATUS_FLAGS;

fn all_live(leases: &[Lease]) -> bool {
    leases.iter().all(is_live)
}

/// An ask the link refuses to send goes again after the first wait of the
/// backoff, not in every gap: the question which instance the device is, a
/// property left out, and a silent object.
#[tokio::test(start_paused = true)]
async fn an_ask_that_failed_waits_as_the_backoff_says() {
    for kind in ["question", "property", "object"] {
        let options = WatchOptions {
            check_every: (kind == "property").then_some(Duration::from_secs(1800)),
            poll_backoff: Backoff::fixed(MINUTE),
            ..WatchOptions::default()
        };
        let case = Case::start(3, options, REQUESTS[1]).await;
        case.lab.strange().await;
        case.lab.silent(|silent| match kind {
            "question" => silent.wildcard = true,
            "object" => silent.objects = vec![ai(2)],
            _ => silent.property = Some((ai(2), FLAGS)),
        });
        let leases = case.watch(3);
        tokio::time::sleep(5 * MINUTE).await;
        assert!(is_live(&leases[0]) && is_live(&leases[2]));
        let from = Instant::now();
        if kind != "object" {
            tokio::time::sleep(30 * MINUTE).await;
            let left_out = || !case.lab.lost(from).is_empty();
            wait(HOUR, "asked alone", left_out).await;
            tokio::time::sleep(HOUR - MINUTE).await;
        }
        let quirks = &case.lab.quirks;
        quirks.unsent_reads.store(true, Ordering::Relaxed);
        tokio::time::sleep(12 * MINUTE).await;
        let unsent = quirks.unsent.load(Ordering::Relaxed);
        // The poll that lost the property asked for the time of restart too,
        // so that is left out as well, and has a wait of its own.
        let asks = if kind == "property" { 2 } else { 1 };
        assert!((5..=13).contains(&(unsent / asks)), "{kind}: {unsent}");
        quirks.unsent_reads.store(false, Ordering::Relaxed);
        drop(leases);
        settle().await;
        case.lab.stop().await;
    }
}

/// Silent objects of a device with nothing to poll, or properties left out
/// that are due again at once: the asks of them go one an interval all the
/// same, not one after the other.
#[tokio::test(start_paused = true)]
async fn one_ask_an_interval_goes_with_nothing_polled() {
    for objects in [true, false] {
        let case = Case::start(6, WatchOptions::default(), REQUESTS[1]).await;
        case.lab.silent(|silent| match objects {
            true => silent.objects = (3..=6).map(ai).collect(),
            false => silent.every = Some(FLAGS),
        });
        let leases = case.watch(6);
        tokio::time::sleep(10 * MINUTE).await;
        assert!(all_live(&leases[..2]) && all_live(&leases[2..]) != objects);
        let from = Instant::now();
        tokio::time::sleep(HOUR).await;
        let asked: Vec<_> = case.lab.lost(from).iter().map(|lost| lost.at).collect();
        let least = if objects { 4 * 55 } else { 6 };
        assert!(asked.len() >= least, "{}", asked.len());
        let close = asked.windows(2).filter(|two| two[1] - two[0] < EVERY);
        assert_eq!(close.count(), 0, "{objects}");
        drop(leases);
        settle().await;
        case.lab.stop().await;
    }
}

/// More silent objects than there are gaps for, and properties left out of
/// twenty points that are due again at once: the two kinds take turns, so
/// neither keeps the other waiting.
#[tokio::test(start_paused = true)]
async fn what_is_left_out_and_what_is_silent_are_asked_in_turn() {
    let (there, all) = (20, 28);
    let case = Case::start(all, values(), REQUESTS[0]).await;
    case.lab.silent(|silent| {
        silent.objects = (there + 1..=all).map(ai).collect();
        silent.every = Some(FLAGS);
    });
    let leases = case.watch(all);
    let started = || {
        let (there, silent) = leases.split_at(there as usize);
        all_live(there) && silent.iter().all(unanswered)
    };
    wait(10 * MINUTE, "started", started).await;
    let left_out = |from| {
        let lost = case.lab.lost(from).into_iter().map(|lost| {
            assert_eq!((lost.service, lost.objects.len()), (RP, 1));
            lost.objects[0].instance_number() <= there
        });
        lost.collect::<Vec<bool>>()
    };
    let from = Instant::now();
    wait(HOUR, "asked again", || left_out(from).contains(&true)).await;
    // Till more than one of them waits.
    tokio::time::sleep(MINUTE).await;
    let from = Instant::now();
    tokio::time::sleep(2 * MINUTE).await;
    let kinds = left_out(from);
    assert!(kinds.len() >= 11, "{}", kinds.len());
    assert!(kinds.windows(2).all(|two| two[0] != two[1]), "{kinds:?}");
    drop(leases);
    case.lab.stop().await;
}

/// The link fails while the points of a lost poll are asked alone, before
/// any of them was answered: whichever ask or probe it is that can't go, no
/// point is taken for a silent object.
#[tokio::test(start_paused = true)]
async fn a_link_that_fails_before_the_proof_makes_no_point_silent() {
    for requests in REQUESTS {
        for asks in 1..=7 {
            let case = Case::start(3, polling(), requests).await;
            let leases = case.watch(3);
            wait(EVERY, "started", || all_live(&leases)).await;
            tokio::time::sleep(2 * EVERY).await;
            let from = Instant::now();
            let tries = usize::from(requests.1) + 1;
            case.lab.silent(|silent| {
                silent.next = tries;
                // The probe is answered, and nothing after it.
                silent.then = [vec![false], vec![true; 10_000]].concat().into();
            });
            let gone = || leases.iter().all(is_unreachable);
            let far = || case.lab.lost(from).len() == tries + asks || gone();
            wait(EVERY + case.budget + 8 * case.one, "asked", far).await;
            let quirks = &case.lab.quirks;
            quirks.unsent_reads.store(true, Ordering::Relaxed);
            for _ in 0..8 * EVERY.as_millis() / TICK.as_millis() {
                assert!(!leases.iter().any(unanswered), "after {asks} asks");
                tokio::time::sleep(TICK).await;
            }
            quirks.unsent_reads.store(false, Ordering::Relaxed);
            case.lab.silent(|silent| silent.then.clear());
            wait(MINUTE + EVERY, "back", || all_live(&leases)).await;
            drop(leases);
            case.lab.stop().await;
        }
    }
}

/// The question which instance the device is, asked alone after an hour, is
/// left unanswered, and the link refuses the probe after it: the device
/// isn't silent for that.
#[tokio::test(start_paused = true)]
async fn a_probe_refused_after_a_lost_question_makes_no_device_silent() {
    let case = Case::start(3, polling(), REQUESTS[1]).await;
    case.lab.silent(|silent| silent.wildcard = true);
    case.lab.strange().await;
    let leases = case.watch(3);
    tokio::time::sleep(30 * MINUTE).await;
    let from = Instant::now();
    let lost = || !case.lab.lost(from).is_empty();
    wait(HOUR, "asked alone", lost).await;
    let quirks = &case.lab.quirks;
    quirks.unsent_reads.store(true, Ordering::Relaxed);
    let refused = || quirks.unsent.load(Ordering::Relaxed) > 0;
    wait(case.one + TICK, "the probe is refused", refused).await;
    quirks.unsent_reads.store(false, Ordering::Relaxed);
    live(&leases.iter().collect::<Vec<_>>(), 6 * EVERY).await;
    drop(leases);
    case.lab.stop().await;
}

/// A device read by ReadProperty, whose points are read for another property
/// before their value: when that goes unanswered in a poll, and then the
/// value once, the value is asked again before the object counts as silent.
#[tokio::test(start_paused = true)]
async fn a_property_lost_before_the_value_is_not_charged_to_it() {
    for requests in REQUESTS {
        let reads = Reads {
            object: vec![FLAGS, PropertyIdentifier::PRESENT_VALUE],
            fallback: Fallback::All,
            ..Reads::value()
        };
        let options = WatchOptions { reads, ..polling() };
        let case = Case::start(1, options, requests).await;
        case.lab.quirks.refuse_rpm.store(true, Ordering::Relaxed);
        let leases = case.watch(1);
        wait(EVERY, "started", || all_live(&leases)).await;
        tokio::time::sleep(2 * EVERY).await;
        let from = Instant::now();
        let tries = usize::from(requests.1) + 1;
        case.lab.silent(|silent| {
            silent.next = tries;
            // The probe, and the value.
            silent.then = vec![false, true].into();
        });
        let lost = || case.lab.lost(from).len() == tries + 1;
        wait(EVERY + case.budget + TICK, "lost", lost).await;
        live(&[&leases[0]], 3 * EVERY).await;
        drop(leases);
        case.lab.stop().await;
    }
}

/// The question which instance the device is rides with every poll. When a
/// poll is lost, a device that has answered it before is asked it first, as
/// a point beside the poll's may be silent like the poll's own; and one that
/// never answered it is asked for a point.
#[tokio::test(start_paused = true)]
async fn a_question_that_rode_with_a_lost_poll_is_a_probe_if_it_was_answered() {
    for requests in REQUESTS {
        // One point polled, as the device's table is full, and one subscribed.
        let case = Case::start(2, WatchOptions::default(), requests).await;
        // An answer would show that the device is there.
        case.lab.client.limits().renew_together();
        case.lab.quirks.full_cov.store(1, Ordering::Relaxed);
        let leases = case.watch(2);
        tokio::time::sleep(3 * EVERY).await;
        let sources = [Phase::Live, Phase::Live];
        assert_eq!([0, 1].map(|at| leases[at].snapshot().state), sources);
        case.lab
            .silent(|silent| silent.objects = vec![ai(1), ai(2)]);
        let within = EVERY + case.budget + 2 * case.one + 2 * TICK;
        wait(within, "found silent", || unanswered(&leases[0])).await;
        drop(leases);
        settle().await;
        case.lab.stop().await;

        // The first reads of a device never asked it are lost with it, and
        // the points then asked alone.
        let case = Case::start(3, polling(), requests).await;
        let from = Instant::now();
        case.lab.silent(|silent| silent.wildcard = true);
        let leases = case.watch(3);
        wait(case.first() + TICK, "started", || all_live(&leases)).await;
        live(&leases.iter().collect::<Vec<_>>(), 2 * MINUTE).await;
        let lost = case.lab.lost(from).into_iter();
        let polls = lost.filter(|lost| lost.at > from + case.first());
        assert!(polls.count() > 0, "a poll was lost");
        drop(leases);
        case.lab.stop().await;
    }
}

/// Which probe of a silence is its fourth is counted from its start: the
/// first three of a later one go once each, wherever the last one ended.
#[tokio::test(start_paused = true)]
async fn each_silence_counts_its_own_probes() {
    let case = Case::start(3, polling(), (1, 3, Place::Local)).await;
    let leases = case.watch(3);
    wait(EVERY, "started", || all_live(&leases)).await;
    for silence in 1..=3 {
        tokio::time::sleep(2 * EVERY).await;
        case.lab.silent(|silent| silent.reads = true);
        let gone = || leases.iter().all(is_unreachable);
        wait(EVERY + case.budget + 2 * case.one, "silent", gone).await;
        let from = Instant::now();
        // Probes after 10, 20 and 40 s; the next waits for 60.
        tokio::time::sleep(90 * EVERY / 10).await;
        assert_eq!(case.lab.lost(from).len(), 3, "silence {silence}");
        case.lab.silent(|silent| silent.reads = false);
        wait(MINUTE + EVERY, "back", || all_live(&leases)).await;
    }
    drop(leases);
    case.lab.stop().await;
}

/// A device that is slow after its silence, and ignores the question it
/// answered before: the probes that go in full ask something else each
/// time, so the second of them finds it.
#[tokio::test(start_paused = true)]
async fn the_probes_in_full_take_the_targets_in_turn() {
    let case = Case::start(3, polling(), (1, 3, Place::Local)).await;
    let leases = case.watch(3);
    wait(EVERY, "started", || all_live(&leases)).await;
    tokio::time::sleep(2 * EVERY).await;
    case.lab.silent(|silent| silent.reads = true);
    let gone = || leases.iter().all(is_unreachable);
    wait(EVERY + case.budget + 2 * case.one, "silent", gone).await;
    case.lab.quirks.late.lock().unwrap().all = case.one * 3 / 2;
    case.lab.silent(|silent| {
        silent.reads = false;
        silent.wildcard = true;
    });
    // Eight probes, two of them in full, and the first poll.
    let within = 8 * MINUTE + 6 * case.one + 3 * case.budget;
    wait(within, "back", || all_live(&leases)).await;
    drop(leases);
    case.lab.stop().await;
}

/// A device that names itself in its polls, and leaves that question
/// unanswered when it is asked alone, holds two objects that never answer,
/// and one lost probe is enough to count it silent. So it does for the poll
/// that finds them, which the question follows; but not for an ask of one of
/// them later, which is no doubt that the device is there: the ask of the
/// other, before the next poll, needs no probe either.
async fn asks_of_two_silent_objects_make_no_device_silent(requests: Requests) {
    for every in [20, 60, 300].map(Duration::from_secs) {
        let options = WatchOptions {
            silent_after: 1,
            poll_every: every,
            ..values()
        };
        // Two requests a poll: the question rides with the first, and
        // the silent ones are in the second.
        let case = Case::start(20, options, requests).await;
        let leases = case.watch(20);
        let polled = || leases.iter().all(|lease| lease.snapshot().polls > 0);
        wait(4 * every, "polled", polled).await;
        case.lab.silent(|silent| {
            silent.objects = vec![ai(19), ai(20)];
            silent.wildcard_alone = true;
        });
        let silent = || case.lab.hub.inner.registry.turns.silent_since();
        let within = every + case.budget + 2 * case.one;
        wait(within, "silent", || silent().is_some()).await;
        let found = silent();
        let known = || leases[18..].iter().all(unanswered);
        wait(every + 2 * MINUTE, "known", known).await;
        let from = Instant::now();
        while from.elapsed() < 10 * every {
            tokio::time::sleep(TICK).await;
            assert!(silent().is_none_or(|at| Some(at) == found), "{requests:?}");
            assert!(leases[..18].iter().all(is_live), "{requests:?}, {every:?}");
        }
        drop(leases);
        case.lab.stop().await;
    }
}

by_case!(
    asks_of_two_silent_objects_make_no_device_silent in REQUESTS:
    the_labs, three_seconds, defaults, three_seconds_routed, defaults_routed,
);

/// With nothing polled, the asks of a silent object are all that is sent
/// between two renewals, or two check reads far apart. So the one after an
/// ask that went unanswered finds that the device is gone, and its subscribed
/// point is unreachable with it.
#[tokio::test(start_paused = true)]
async fn the_asks_of_a_silent_object_find_the_device_gone_with_nothing_polled() {
    for requests in REQUESTS {
        for check_every in [None, Some(HOUR)] {
            let options = WatchOptions {
                check_every,
                ..WatchOptions::default()
            };
            let case = Case::start(2, options, requests).await;
            case.lab.silent(|silent| silent.objects = vec![ai(2)]);
            let leases = case.watch(2);
            let known = || is_live(&leases[0]) && unanswered(&leases[1]);
            wait(5 * MINUTE, "known", known).await;
            case.lab.silent(|silent| silent.reads = true);
            // Its waits are 10, 20 and 40 s.
            let within = 7 * EVERY + 4 * case.one + case.budget;
            wait(within, "gone", || is_unreachable(&leases[0])).await;
            drop(leases);
            case.lab.stop().await;
        }
    }
}
