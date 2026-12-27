//! Points a device never answers in one request, though it answers each of
//! them alone and other requests of that size (#3188): its answer to them is
//! what is too large.

use std::ops::RangeInclusive;

use super::super::PointOptions;
use super::super::hub::{Hub, POINT_PROPERTIES, Source};
use super::super::test_lab::lab_at;
use super::*;

const HOUR: Duration = Duration::from_secs(3600);

/// The device leaves requests unanswered that name more than `most` of AI
/// `inputs`.
fn drops(case: &Case, (inputs, most): (impl Iterator<Item = u32>, usize)) {
    let inputs = inputs.map(ai).collect();
    case.lab
        .silent(|silent| silent.together = vec![(inputs, most)]);
}

/// The device answers them all again.
fn cured(case: &Case) {
    case.lab.silent(|silent| silent.together.clear());
}

/// How long `misses` polls take that lose a request each, at most, with the
/// asks of points one by one that lose one too.
fn finding(case: &Case, misses: u32) -> Duration {
    (EVERY + case.budget + 4 * case.one) * (misses + 1)
}

/// How long [`costs`] looks, which is well within the hour a split stands.
const LOOK: Duration = Duration::from_secs(600);

/// For ten minutes the device leaves nothing unanswered, every point is read
/// in each poll, and each poll takes so many requests, of both services.
async fn costs(case: &Case, leases: &[&Lease], (rpm, rp): (usize, usize), what: &str) {
    let from = Instant::now();
    let oldest = live(leases, LOOK).await;
    assert!(oldest <= EVERY + TICK, "{what}: {oldest:?}");
    assert_eq!(case.lab.lost(from), [], "{what}");
    let polls = case.polls(from).len();
    assert!(polls.abs_diff(60) <= 1, "{what}: {polls} polls");
    let sent = (case.lab.sent(RPM, from), case.lab.sent(RP, from));
    assert_eq!(sent, (polls * rpm, polls * rp), "{what}");
}

/// The device always drops the second of two requests of the same size. After
/// two misses it is asked for in two; a half dropped too is split again, down
/// to one point, which goes property by property. Every point stays live
/// meanwhile, and then no poll loses a request any more, but takes one more
/// for each split. The size of the device's requests is as before.
#[tokio::test(start_paused = true)]
async fn a_request_always_dropped_beside_others_is_split() {
    for requests in REQUESTS {
        // The points it doesn't answer together, and how many it does; the
        // polls that lose a request until the splits are found; and what
        // each takes then, by ReadPropertyMultiple and by ReadProperty.
        for (dropped, misses, normal) in [
            // In two; in four, by one more split of each half.
            ((17..=32, 8), 2, (3, 0)),
            ((17..=32, 4), 6, (5, 0)),
            // Two points beside each other: down to one of each.
            ((17..=18, 1), 8, (6, 0)),
            // One point, for whose two properties there is no request.
            ((32..=32, 0), 10, (5, 2)),
        ] {
            let case = Case::start(32, values(), requests).await;
            let leases = case.watch(32);
            let all: Vec<&Lease> = leases.iter().collect();
            tokio::time::sleep(EVERY / 2).await;
            let what = format!("{requests:?} {dropped:?}");
            let from = Instant::now();
            drops(&case, dropped);
            let oldest = live(&all, finding(&case, misses as u32)).await;
            let late = EVERY + case.budget + 4 * case.one + TICK;
            assert!(oldest <= late, "{what}: {oldest:?}");
            let lost = case.lab.lost(from);
            let tries = usize::from(requests.1) + 1;
            // With as many attempts as the settings allow, once a poll.
            let polls = lost.chunk_by(|a, b| b.at - a.at == case.one && a.objects == b.objects);
            let full = polls.filter(|lost| lost.len() == tries).count();
            // Without retries so has each ask alone, that of a point which
            // answers no request for both but was in one with others.
            let alone = match tries == 1 && normal.1 > 0 {
                true => misses - 2,
                false => 0,
            };
            assert_eq!(full, misses + alone, "{what}: {lost:?}");
            costs(&case, &all, normal, &what).await;
            assert_eq!(case.lab.client.rpm_limit(&lab_at()), None, "{what}");
            drop(leases);
            case.lab.stop().await;
        }
    }
}

/// So is a request for points of all the properties a watch reads by
/// default, three to a request.
#[tokio::test(start_paused = true)]
async fn points_of_many_properties_are_split_too() {
    let case = Case::start(6, polling(), (3, 0)).await;
    let leases = case.watch(6);
    let all: Vec<&Lease> = leases.iter().collect();
    tokio::time::sleep(EVERY / 2).await;
    drops(&case, (6..=6, 0));
    live(&all, finding(&case, 6)).await;
    costs(&case, &all, (3, POINT_PROPERTIES.len()), "one of six").await;
    drop(leases);
    case.lab.stop().await;
}

/// A device that drops by size has two requests of that size: each second
/// miss halves its size, and that alone. No points are split for it, as the
/// next hour shows: one request tests the size, and with that answered each
/// poll is as it was.
#[tokio::test(start_paused = true)]
async fn a_miss_that_halves_the_size_splits_no_points() {
    for requests in LONG {
        for inputs in [16, 32] {
            let case = Case::start(inputs, values(), requests).await;
            let leases = case.watch(inputs);
            let all: Vec<&Lease> = leases.iter().collect();
            tokio::time::sleep(EVERY / 2).await;
            let what = format!("{requests:?} {inputs}");
            let from = Instant::now();
            drops(&case, (1..=inputs, 8));
            live(&all, finding(&case, 2)).await;
            let lost = case.lab.lost(from).len();
            assert_eq!(lost, 2 * (usize::from(requests.1) + 1), "{what}");
            assert!(case.lab.client.rpm_limit(&lab_at()).is_some(), "{what}");
            let normal = inputs as usize / 16;
            costs(&case, &all, (2 * normal, 0), &what).await;

            cured(&case);
            let hour = (Instant::now(), HOUR - LOOK + 2 * finding(&case, 2));
            live(&all, hour.1).await;
            assert_eq!(case.lab.client.rpm_limit(&lab_at()), None, "{what}");
            // One test, right after a poll, and the next poll is whole. A
            // split would need a test of its own first, as it cuts the
            // points a larger request is made of.
            let sent = case.lab.sent_at(RPM);
            let polls = case.polls(hour.0);
            let ends = polls.iter().skip(1).copied().chain([Instant::now()]);
            let mut each: Vec<usize> = polls
                .iter()
                .zip(ends)
                .map(|(from, to)| sent.iter().filter(|at| (*from..to).contains(at)).count())
                .collect();
            each.dedup();
            assert_eq!(each, [2 * normal, 2 * normal + 1, normal], "{what}");
            costs(&case, &all, (normal, 0), &what).await;
            drop(leases);
            case.lab.stop().await;
        }
    }
}

/// The device was silent for an hour, so the tests of three splits are due at
/// once when it is back, and so is a point that never answered before: that
/// one waits for no more than one of them.
#[tokio::test(start_paused = true)]
async fn many_tests_due_at_once_do_not_hold_up_a_silent_point() {
    for requests in LONG {
        let case = Case::start(33, values(), requests).await;
        case.lab.silent(|silent| silent.objects = vec![ai(33)]);
        let leases = case.watch(33);
        let (last, others) = leases.split_last().unwrap();
        let others: Vec<&Lease> = others.iter().collect();
        tokio::time::sleep(finding(&case, 1)).await;
        drops(&case, (17..=32, 4));
        live(&others, finding(&case, 6)).await;
        let from = Instant::now();
        live(&others, LOOK).await;
        let batches = |from| {
            let lost = case.lab.lost(from).into_iter();
            let mut batches: Vec<_> = lost.map(|lost| lost.objects).collect();
            batches.retain(|objects| objects.len() > 1);
            batches.dedup();
            batches
        };
        assert!(
            batches(from).is_empty(),
            "{requests:?}: the splits are found"
        );

        case.lab.silent(|silent| silent.reads = true);
        tokio::time::sleep(HOUR).await;
        let back = Instant::now();
        case.lab.silent(|silent| {
            silent.reads = false;
            silent.objects.clear();
        });
        while last.snapshot().state != Phase::Live {
            assert!(back.elapsed() < HOUR, "{requests:?}");
            tokio::time::sleep(TICK).await;
        }
        let before = batches(back).len();
        assert!(before <= 1, "{requests:?}: {before} tests went first");
        live(&others, 4 * finding(&case, 1)).await;
        assert_eq!(batches(back).len(), 3, "{requests:?}: all have gone");
        drop(leases);
        case.lab.stop().await;
    }
}

/// An hour after a split its points are asked together once more, after a
/// poll. Answered, that ends the splits of all of them; unanswered, it goes
/// with as many attempts as end one timeout after the next poll is due, no
/// point changes state, no poll is later than that, and it goes once an
/// hour. A half that is answered whole again ends its own split.
#[tokio::test(start_paused = true)]
async fn a_split_is_tested_an_hour_later() {
    for requests in LONG {
        // How many of them the device answers for together an hour later, and
        // the requests of a poll then, and the tests lost.
        for (most, normal, lost) in [(None, 2, 0), (Some(8), 3, 1), (Some(4), 5, 3)] {
            let case = Case::start(32, values(), requests).await;
            let leases = case.watch(32);
            let all: Vec<&Lease> = leases.iter().collect();
            tokio::time::sleep(EVERY / 2).await;
            let what = format!("{requests:?}, then {most:?}");
            drops(&case, (17..=32, 4));
            live(&all, finding(&case, 6)).await;
            costs(&case, &all, (5, 0), &what).await;

            match most {
                Some(most) => drops(&case, (17..=32, most)),
                None => cured(&case),
            }
            let from = Instant::now();
            let oldest = live(&all, HOUR - LOOK + 2 * EVERY).await;
            // With the client's defaults that is two attempts.
            let attempts = if requests.1 > 0 { 2 } else { 1 };
            let late = if lost > 0 { attempts - 1 } else { 0 };
            assert!(oldest <= EVERY + case.one * late + TICK, "{oldest:?}");
            let gone = case.lab.lost(from);
            assert_eq!(gone.len(), lost * attempts as usize, "{what}: {gone:?}");
            assert_eq!(case.lab.sent(RP, from), 0, "{what}");
            assert_eq!(case.lab.client.rpm_limit(&lab_at()), None, "{what}");
            costs(&case, &all, (normal, 0), &what).await;
            drop(leases);
            case.lab.stop().await;
        }
    }
}

/// A point of a split that goes ends it, and one that goes between two misses
/// has them counted anew; a point that comes, or goes from the others, does
/// neither.
#[tokio::test(start_paused = true)]
async fn a_point_that_goes_ends_its_split() {
    for requests in REQUESTS {
        let case = Case::start(40, values(), requests).await;
        let mut leases = case.watch(32);
        tokio::time::sleep(EVERY / 2).await;
        let tries = usize::from(requests.1) + 1;
        let what = format!("{requests:?}");
        // One poll loses the request, the next is answered for the others.
        drops(&case, (17..=32, 8));
        let from = Instant::now();
        let once = || case.lab.lost(from).len() == tries;
        wait(finding(&case, 1), &what, once).await;
        settle_poll(&case).await;
        leases.remove(20);
        let from = Instant::now();
        let all: Vec<&Lease> = leases.iter().collect();
        live(&all, finding(&case, 2)).await;
        assert_eq!(case.lab.lost(from).len(), 2 * tries, "{what}: anew");
        costs(&case, &all, (3, 0), &what).await;

        // One that comes is asked with those of no split, and one of those
        // may go.
        let point = vec![(object(ai(40)), PointOptions::default())];
        leases.extend(case.lab.hub.watch_all(point).unwrap());
        leases.remove(3);
        tokio::time::sleep(2 * TICK).await;
        let all: Vec<&Lease> = leases.iter().collect();
        costs(&case, &all, (3, 0), &what).await;

        // One of its own ends it: all are asked together again.
        let from = Instant::now();
        leases.remove(25);
        let all: Vec<&Lease> = leases.iter().collect();
        live(&all, finding(&case, 2)).await;
        assert_eq!(case.lab.lost(from).len(), 2 * tries, "{what}: again");
        costs(&case, &all, (3, 0), &what).await;
        drop(leases);
        case.lab.stop().await;
    }
}

/// Where check reads ride with polled points, other ones in each poll, the
/// polled points are asked apart from them first: that alone is one request
/// more a poll, and no check fails.
#[tokio::test(start_paused = true)]
async fn polled_points_are_asked_apart_from_check_reads() {
    // With the client's defaults a poll that loses a request runs past the
    // next two, whose checks then ride with the one after them.
    for requests in [REQUESTS[0], REQUESTS[1]] {
        let options = WatchOptions {
            subscribe: true,
            max_subscriptions: Some(24),
            check_every: Some(3 * EVERY),
            ..values()
        };
        let case = Case::start(48, options, requests).await;
        let points = |inputs: RangeInclusive<u32>| {
            let points = inputs.map(|n| (object(ai(n)), PointOptions::default()));
            case.lab.hub.watch_all(points.collect()).unwrap()
        };
        // Eight are checked in each poll, and two dozen polled, for which no
        // subscription is left.
        let mut checked = Vec::new();
        for first in [1, 9, 17] {
            checked.extend(points(first..=first + 7));
            // Each is due by the poll after the last group's.
            tokio::time::sleep(EVERY - TICK).await;
        }
        let polled = points(25..=48);
        tokio::time::sleep(3 * EVERY).await;
        let polled: Vec<&Lease> = polled.iter().collect();
        let what = format!("{requests:?}");
        costs(&case, &polled, (2, 0), &what).await;

        let from = Instant::now();
        drops(&case, ((1..=24).chain(41..=48), 8));
        live(&polled, finding(&case, 2)).await;
        let lost = case.lab.lost(from).len();
        assert_eq!(lost, 2 * (usize::from(requests.1) + 1), "{what}");
        costs(&case, &polled, (3, 0), &what).await;
        for lease in &checked {
            let snapshot = lease.snapshot();
            assert_eq!(snapshot.check_failures, 0, "{what}: {snapshot:?}");
            assert_eq!(snapshot.source, Some(Source::Cov), "{what}: {snapshot:?}");
        }
        drop((polled, checked));
        case.lab.stop().await;
    }
}

/// Wait until the poll out has ended, and its points are read.
async fn settle_poll(case: &Case) {
    tokio::time::sleep(case.budget + 2 * case.one).await;
}

/// A split belongs to the watch that found it: another hub of the client
/// that watches the same points finds its own, and neither changes the size
/// of the device's requests, or what the other asks.
#[tokio::test(start_paused = true)]
async fn a_split_is_one_hubs_own() {
    for requests in REQUESTS {
        let case = Case::start(32, values(), requests).await;
        let leases = case.watch(32);
        let all: Vec<&Lease> = leases.iter().collect();
        tokio::time::sleep(EVERY / 2).await;
        let tries = usize::from(requests.1) + 1;
        drops(&case, (17..=32, 8));
        live(&all, finding(&case, 2)).await;
        costs(&case, &all, (3, 0), "the first").await;

        // Its one request is dropped beside those of the other hub.
        let from = Instant::now();
        let other = Hub::new(case.lab.client.clone(), values()).unwrap();
        let points = (17..=32).map(|n| (object(ai(n)), PointOptions::default()));
        let more = other.watch_all(points.collect()).unwrap();
        tokio::time::sleep(2 * TICK).await;
        let both: Vec<&Lease> = leases.iter().chain(&more).collect();
        live(&both, 2 * finding(&case, 2)).await;
        assert_eq!(case.lab.lost(from).len(), 2 * tries, "{requests:?}");
        assert_eq!(case.lab.client.rpm_limit(&lab_at()), None);
        let from = Instant::now();
        live(&both, LOOK).await;
        assert_eq!(case.lab.lost(from), []);
        let sent = case.lab.sent(RPM, from);
        assert!(sent.abs_diff(60 * (3 + 2)) <= 5, "{requests:?} {sent}");
        assert_eq!(case.lab.sent(RP, from), 0);
        drop((leases, more));
        assert!(other.shutdown(Duration::from_secs(30)).await);
        drop(other);
        case.lab.stop().await;
    }
}
