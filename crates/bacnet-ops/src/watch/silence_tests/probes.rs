//! What a silent device is asked, one probe after each wait: every second
//! time which instance it is, so that a device most of whose points are gone
//! is found soon, and its points in turn.
//!
//! Each point starts by itself here ([`texts`]), so the request that finds
//! the device silent asks for one.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_types::enums::ObjectType;
use bacnet_types::primitives::ObjectIdentifier;
use tokio::time::Instant;

use super::super::hub::{Lease, WatchOptions};
use super::super::test_lab::bv;
use super::{Case, EVERY, REQUESTS, Requests, is_live, is_unreachable, texts, values, wait};

const MINUTE: Duration = Duration::from_secs(60);

/// The question which instance the device is.
fn question() -> ObjectIdentifier {
    let device = ObjectIdentifier::WILDCARD_INSTANCE;
    ObjectIdentifier::new(ObjectType::DEVICE, device).unwrap()
}

/// What each probe since `from` asked for, none of which was answered.
fn probes(case: &Case, from: Instant) -> Vec<ObjectIdentifier> {
    let lost = case.lab.lost(from).into_iter();
    lost.map(|lost| {
        assert_eq!(lost.objects.len(), 1, "{lost:?}");
        lost.objects[0]
    })
    .collect()
}

/// The lab's requests, and those of a device behind a router, each sent once.
const PLACED: [Requests; 2] = [REQUESTS[0], REQUESTS[3]];

/// `inputs` points of a device that answers, and then nothing.
async fn silent(requests: Requests, inputs: u32, ignores: bool) -> (Case, Vec<Lease>) {
    let case = Case::start(inputs, texts(), requests).await;
    case.lab.silent(|silent| silent.wildcard = ignores);
    case.lab.strange().await;
    let leases = case.watch_texts(1..=inputs);
    wait(MINUTE, "started", || leases.iter().all(is_live)).await;
    tokio::time::sleep(3 * EVERY).await;
    case.lab.quirks.muted.store(true, Ordering::Relaxed);
    let gone = || leases.iter().all(is_unreachable);
    wait(MINUTE, "silent", gone).await;
    (case, leases)
}

/// The probes that settle the doubt are the question and a point in turn
/// too, those the lost request asked for last, and of those never heard the
/// last watched first. The question goes first,
/// though the lost request asked it too, if the device answered it before;
/// and second when it never did and that request asked it, or left it
/// unanswered.
#[tokio::test(start_paused = true)]
async fn the_question_goes_first_unless_it_may_be_why() {
    let ask = None;
    let first = |a, b| vec![ask, Some(a), ask, Some(b), ask];
    let second = |a, b, c| vec![Some(a), ask, Some(b), ask, Some(c)];
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Before {
        /// It is silent as the watch starts.
        NeverHeard,
        /// The discovery table names it, so no start asks it.
        NeverAsked,
        Answers,
        Ignores,
    }
    let kinds = [
        (Before::NeverHeard, first(6, 5)),
        (Before::NeverAsked, second(4, 5, 6)),
        (Before::Answers, first(4, 5)),
        (Before::Ignores, second(4, 5, 6)),
    ];
    for (requests, (before, expected)) in PLACED.iter().flat_map(|r| kinds.clone().map(|k| (*r, k)))
    {
        let options = WatchOptions {
            silent_after: 5,
            ..texts()
        };
        let case = Case::start(6, options, requests).await;
        case.lab
            .silent(|silent| silent.wildcard = before == Before::Ignores);
        if before != Before::NeverAsked {
            case.lab.strange().await;
        }
        let reads = |reads| case.lab.silent(|silent| silent.reads = reads);
        reads(before == Before::NeverHeard);
        let mut from = Instant::now();
        let leases = case.watch_texts(1..=6);
        if before != Before::NeverHeard {
            wait(MINUTE, "started", || leases.iter().all(is_live)).await;
            if before != Before::NeverAsked {
                // Left out as it rode with the time of restart, the question
                // goes alone once more before that is for long.
                tokio::time::sleep(3 * EVERY).await;
            }
            from = Instant::now();
            reads(true);
        }
        let gone = || leases.iter().all(is_unreachable);
        wait(MINUTE, "silent", gone).await;
        let lost = case.lab.lost(from).into_iter();
        let mut lost = lost.map(|lost| lost.objects);
        let request = lost.next().expect("a request");
        let probes: Vec<_> = lost.take(5).collect();
        let asked = expected.into_iter();
        let asked: Vec<_> = asked
            .map(|input| vec![input.map_or_else(question, bv)])
            .collect();
        assert_eq!(probes, asked, "{before:?}");
        let rode = request.contains(&question());
        let rides = matches!(before, Before::NeverAsked | Before::Answers);
        assert_eq!(rode, rides, "{before:?}");
        drop(leases);
        case.lab.stop().await;
    }
}

/// Every second probe is the question, and the others go to one point after
/// another. The fourth, eighth and so on have every attempt: those have
/// turns of their own, from the question. So it is for a device known to
/// leave the question unanswered too, but for the probe that found it silent:
/// that went to a point, so the next is the question.
#[tokio::test(start_paused = true)]
async fn every_second_probe_asks_which_instance_it_is() {
    let ask = None;
    // The request that was lost asked for points 1 to 3, so they come after
    // the others.
    let answers = [
        [Some(4), ask, Some(5), ask],
        [ask, Some(6), ask, Some(1)],
        [Some(2), ask, Some(3), ask],
        [ask, Some(4), ask, Some(2)],
    ];
    // Here the probe that found it silent went to the fourth, which comes
    // last now.
    let ignores = [
        [ask, Some(5), ask, ask],
        [Some(6), ask, Some(1), Some(1)],
        [ask, Some(2), ask, ask],
        [Some(3), ask, Some(4), Some(2)],
    ];
    let kinds = [(answers, false), (ignores, true)];
    for (requests, (expected, ignored)) in PLACED.iter().flat_map(|r| kinds.map(|k| (*r, k))) {
        let (case, leases) = silent(requests, 6, ignored).await;
        // Noted from here on.
        case.lab.silent(|silent| silent.reads = true);
        case.lab.quirks.muted.store(false, Ordering::Relaxed);
        let from = Instant::now();
        tokio::time::sleep(18 * MINUTE).await;
        let asked = probes(&case, from);
        let expected = expected.concat().into_iter();
        let expected: Vec<_> = expected
            .map(|input| input.map_or_else(question, bv))
            .collect();
        assert_eq!(asked[..expected.len()], expected[..], "ignored: {ignored}");
        drop(leases);
        case.lab.stop().await;
    }
}

/// The point whose start found the device silent may be all that is, so the
/// probes that go to points take it last. One whose first read was answered
/// on a second try is no such point, however long its subscription took
/// after that: it keeps its place before the others.
#[tokio::test(start_paused = true)]
async fn the_point_that_found_the_silence_is_probed_last() {
    for (second_try, requests) in [false, true]
        .into_iter()
        .flat_map(|t| PLACED.map(|r| (t, r)))
    {
        let options = WatchOptions {
            subscribe: second_try,
            ..values()
        };
        let case = Case::start(4, options, requests).await;
        case.lab.quirks.late.lock().unwrap().all = case.one / 10;
        case.lab.silent(|silent| {
            silent.next = 1;
            // The question, the second try, which reads each of the four
            // properties of a first read and the two state texts, and the
            // subscription are answered; or nothing is.
            silent.then = [!second_try; 8].into();
            silent.then.extend([true; 100]);
        });
        let leases = case.watch_texts(1..=4);
        wait(MINUTE, "silent", || leases.iter().all(is_unreachable)).await;
        let from = Instant::now();
        tokio::time::sleep(10 * MINUTE).await;
        let mut asked = probes(&case, from);
        asked.retain(|asked| *asked != question());
        let first = |n| asked.iter().position(|asked| *asked == bv(n));
        let (found, expected) = if second_try { (2, 1) } else { (1, 2) };
        assert_eq!(first(expected), Some(0), "{asked:?}");
        assert!(first(found) > first(3), "{asked:?}");
        drop(leases);
        case.lab.stop().await;
    }
}

/// A device that is back without the first eight of its 28 points, wherever
/// in its silence that is: it is found by the question, the third probe at
/// the latest, and the twenty others are read again within the polls that find
/// out about the eight.
#[tokio::test(start_paused = true)]
async fn a_device_is_found_with_its_first_points_gone() {
    let afters = [1, 15, 35, 100, 200, 300, 400, 900];
    for (requests, after) in PLACED.iter().flat_map(|r| afters.map(|a| (*r, a))) {
        let (case, leases) = silent(requests, 28, false).await;
        tokio::time::sleep(Duration::from_secs(after)).await;
        case.lab
            .silent(|silent| silent.objects = (1..=8).map(bv).collect());
        case.lab.quirks.muted.store(false, Ordering::Relaxed);
        let from = Instant::now();
        let read = |lease: &Lease| is_live(lease) && lease.snapshot().updated >= Some(from);
        let healthy = || leases[8..].iter().all(read);
        let within = 3 * (MINUTE + case.one) + 4 * EVERY;
        wait(within, "found", healthy).await;
        drop(leases);
        case.lab.stop().await;
    }
}

/// A device that never answers the question is found by whichever point
/// answers alone, within one turn of the points, whether it is known to
/// leave the question unanswered or was never heard: that takes every second
/// probe, and every eighth goes to a point in a turn of its own.
#[tokio::test(start_paused = true)]
async fn a_device_that_ignores_the_question_is_found_by_its_points() {
    const POINTS: u32 = 6;
    for (requests, known) in PLACED.iter().flat_map(|r| [true, false].map(|k| (*r, k))) {
        let turn = (MINUTE + Duration::from_secs(requests.0)) * POINTS * 8 / 3;
        for alive in 1..=POINTS {
            let (case, leases) = if known {
                silent(requests, POINTS, true).await
            } else {
                let case = Case::start(POINTS, texts(), requests).await;
                case.lab.strange().await;
                case.lab.quirks.muted.store(true, Ordering::Relaxed);
                let leases = case.watch(POINTS);
                (case, leases)
            };
            tokio::time::sleep(10 * MINUTE).await;
            case.lab.silent(|silent| {
                silent.wildcard = true;
                silent.objects = (1..=POINTS).filter(|n| *n != alive).map(bv).collect();
            });
            case.lab.quirks.muted.store(false, Ordering::Relaxed);
            let point = &leases[alive as usize - 1];
            wait(turn + 2 * EVERY, "found", || is_live(point)).await;
            drop(leases);
            case.lab.stop().await;
        }
    }
}
