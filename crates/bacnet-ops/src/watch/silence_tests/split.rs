//! Points a device never answers in one request, though it answers each of
//! them alone and other requests of that size (#3188): its answer to them is
//! what is too large.

use std::sync::atomic::Ordering;

use bacnet_transport::test_transport::TestTransport;

use super::super::PointOptions;
use super::super::hub::{Hub, POINT_PROPERTIES};
use super::super::test_cases::by_case;
use super::super::test_lab::lab_at;
use super::*;
use crate::client::Client;
use crate::device::test_bus::failure::Failure;

pub(super) const HOUR: Duration = Duration::from_secs(3600);

/// The device leaves requests unanswered that name more than `most` of AI
/// `inputs`.
pub(super) fn drops(case: &Case, (inputs, most): (impl Iterator<Item = u32>, usize)) {
    let inputs = inputs.map(ai).collect();
    case.lab
        .silent(|silent| silent.together = vec![(inputs, most)]);
}

/// The device answers them all again.
pub(super) fn cured(case: &Case) {
    case.lab.silent(|silent| silent.together.clear());
}

/// How long `misses` polls take that lose a request each, at most, with the
/// asks of points one by one that lose one too.
pub(super) fn finding(case: &Case, misses: u32) -> Duration {
    (EVERY + case.budget + 4 * case.one) * (misses + 1)
}

/// How long [`costs`] looks, which is well within the hour a split stands.
const LOOK: Duration = Duration::from_secs(600);

/// For ten minutes the device leaves nothing unanswered, every point is read
/// in each poll, and each poll takes so many requests, of both services.
pub(super) async fn costs(case: &Case, leases: &[&Lease], (rpm, rp): (usize, usize), what: &str) {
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
/// two misses it is asked for in two; a half dropped too is split at once,
/// down to one point, which goes property by property. Every point stays live
/// meanwhile, and then no poll loses a request any more, but takes one more
/// for each split. The size of the device's requests is as before.
async fn a_request_always_dropped_beside_others_is_split(requests: Requests) {
    // The points it doesn't answer together, and how many it does; the
    // polls that lose a request until the splits are found; and what
    // each takes then, by ReadPropertyMultiple and by ReadProperty.
    for (dropped, misses, normal) in [
        // In two; in four, by one more split of each half.
        ((17..=32, 8), 2, (3, 0)),
        ((17..=32, 4), 4, (5, 0)),
        // Two points beside each other: down to one of each.
        ((17..=18, 1), 5, (6, 0)),
        // One point, for whose two properties there is no request.
        ((32..=32, 0), 6, (5, 2)),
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
            true => misses - 1,
            false => 0,
        };
        assert_eq!(full, misses + alone, "{what}: {lost:?}");
        costs(&case, &all, normal, &what).await;
        assert_eq!(case.lab.client.rpm_limit(&case.lab.at), None, "{what}");
        drop(leases);
        case.lab.stop().await;
    }
}

by_case!(
    a_request_always_dropped_beside_others_is_split in REQUESTS:
    the_labs, three_seconds, defaults, three_seconds_routed, defaults_routed,
);

/// A half that loses one answer by chance, though the device takes it, is
/// split at once too. That costs one request more a poll for an hour, and no
/// more budgets, and changes nothing of the size of requests.
#[tokio::test(start_paused = true)]
async fn a_half_lost_by_chance_costs_one_request_for_an_hour() {
    for requests in LONG {
        let mut case = Case::start(32, values(), requests).await;
        case.lab.rest();
        let leases = case.watch(32);
        let all: Vec<&Lease> = leases.iter().collect();
        tokio::time::sleep(EVERY / 2).await;
        let what = format!("{requests:?}");
        let whole: (Vec<_>, usize) = ((17..=32).map(ai).collect(), 8);
        let half = ((25..=32).map(ai).collect(), 7);
        case.lab
            .silent(|silent| silent.together = vec![whole.clone()]);
        live(&all, finding(&case, 2)).await;
        costs(&case, &all, (3, 0), &what).await;

        let from = Instant::now();
        case.lab.silent(|silent| silent.together.push(half));
        while case.budgets_lost(from) == 0 {
            tokio::time::sleep(TICK).await;
        }
        case.lab.silent(|silent| silent.together = vec![whole]);
        live(&all, finding(&case, 0)).await;
        costs(&case, &all, (4, 0), &what).await;
        assert_eq!(case.budgets_lost(from), 1, "{what}");
        assert_eq!(case.lab.client.rpm_limit(&case.lab.at), None, "{what}");
        live(&all, HOUR - LOOK).await;
        costs(&case, &all, (3, 0), &what).await;
        drop(leases);
        case.lab.stop().await;
    }
}

/// A device that aborts each poll that asks its name, whether it says it
/// alone or not, and drops the request asked again without the question: its
/// abort is neither a miss of these points nor an answer to them, so they are
/// asked in two after two polls all the same, and no request is lost then.
#[tokio::test(start_paused = true)]
async fn a_poll_asked_again_without_the_question_is_one_miss() {
    for (requests, says) in REQUESTS.into_iter().flat_map(|r| [(r, false), (r, true)]) {
        let what = format!("{requests:?}, says its name alone {says}");
        let case = Case::start(32, values(), requests).await;
        let leases = case.watch(32);
        let all: Vec<&Lease> = leases.iter().collect();
        polled_once().await;
        let from = Instant::now();
        case.lab.unnamed(|unnamed| {
            unnamed.polls = Some(Failure::BUSY);
            unnamed.alone = (!says).then_some(Failure::BUSY);
        });
        // Those the question rides with.
        drops(&case, (1..=16, 8));
        live(&all, finding(&case, 2)).await;
        let lost = case.lab.lost(from).len();
        assert_eq!(lost, 2 * (usize::from(requests.1) + 1), "{what}");
        assert_eq!(case.lab.client.rpm_limit(&lab_at()), None, "{what}");

        let from = Instant::now();
        let oldest = live(&all, LOOK).await;
        assert!(oldest <= EVERY + TICK, "{what}: {oldest:?}");
        assert_eq!(case.lab.lost(from), [], "{what}");
        let (_, polls) = case.lab.asked(from);
        assert!(!polls.is_empty() == says, "{what}: {polls:?}");
        let sent = case.lab.sent(RPM, from) - polls.len();
        assert!(sent.abs_diff(3 * 60) <= 3, "{what}: {sent}");
        drop(leases);
        case.lab.stop().await;
    }
}

/// So is a request for points of all the properties a watch reads by
/// default, three to a request.
#[tokio::test(start_paused = true)]
async fn points_of_many_properties_are_split_too() {
    let case = Case::start(6, polling(), REQUESTS[1]).await;
    let leases = case.watch(6);
    let all: Vec<&Lease> = leases.iter().collect();
    tokio::time::sleep(EVERY / 2).await;
    drops(&case, (6..=6, 0));
    live(&all, finding(&case, 6)).await;
    costs(&case, &all, (3, POINT_PROPERTIES.len()), "one of six").await;
    drop(leases);
    case.lab.stop().await;
}

/// A device that drops by size has two requests of that size: the second
/// miss halves its size, and that alone. No points are split for it, as the
/// next hour shows: one request for the points of each miss tests the size,
/// and with those answered each poll is as it was.
async fn a_miss_halves_the_size_alone(requests: Requests) {
    for inputs in [16, 32] {
        let mut case = Case::start(inputs, values(), requests).await;
        case.lab.rest();
        let leases = case.watch(inputs);
        let all: Vec<&Lease> = leases.iter().collect();
        polled_once().await;
        let what = format!("{requests:?} {inputs}");
        let from = Instant::now();
        drops(&case, (1..=inputs, 8));
        live(&all, finding(&case, 2)).await;
        let lost = case.lab.lost(from).len();
        assert_eq!(lost, 2 * (usize::from(requests.1) + 1), "{what}");
        assert!(case.lab.client.rpm_limit(&case.lab.at).is_some(), "{what}");
        let normal = inputs as usize / 16;
        costs(&case, &all, (2 * normal, 0), &what).await;

        cured(&case);
        let from = Instant::now();
        live(&all, HOUR - LOOK + 2 * finding(&case, 2)).await;
        assert_eq!(case.lab.client.rpm_limit(&case.lab.at), None, "{what}");
        // Each test goes right after a poll, one for each request missed, and
        // then the polls are whole. A split would need tests of its own
        // first, as it cuts the points a larger request is made of.
        let sent = case.lab.sent_at(RPM);
        let polls = case.polls(from);
        let ends = polls.iter().skip(1).copied().chain([Instant::now()]);
        let each = polls.iter().zip(ends).map(|(from, to)| {
            let sent = sent.iter().filter(|at| (*from..to).contains(at));
            sent.count()
        });
        let each: Vec<usize> = each.collect();
        let runs: Vec<(usize, usize)> = each
            .chunk_by(|a, b| a == b)
            .map(|run| (run[0], run.len()))
            .collect();
        let small = 2 * normal;
        assert!(
            matches!(runs[..], [(before, _), (test, tests), (after, _)]
                if (before, test, tests, after) == (small, small + 1, normal, normal)),
            "{what}: {runs:?}"
        );
        costs(&case, &all, (normal, 0), &what).await;
        drop(leases);
        case.lab.stop().await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_miss_that_halves_the_size_splits_no_points() {
    a_miss_halves_the_size_alone(LONG[0]).await;
}

#[tokio::test(start_paused = true)]
async fn a_miss_that_halves_the_size_at_the_defaults_splits_no_points() {
    a_miss_halves_the_size_alone(LONG[1]).await;
}

/// A limit that ends though this hub didn't test it, by another's test or as
/// the client forgets the address's sizes, ends the misses that made it: one
/// more lost answer is a first one, and splits no points.
#[tokio::test(start_paused = true)]
async fn a_limit_ended_elsewhere_ends_the_misses_that_made_it() {
    type End = fn(&Client<TestTransport>);
    let tested: End = |client| client.size_tested(&lab_at(), 32, false);
    let forgotten: End = |client| {
        for instance in [1, 2] {
            client.forget_sizes(&[(lab_at(), Some(instance))], false);
        }
    };
    for (end, what) in [(tested, "tested"), (forgotten, "forgotten")] {
        let case = Case::start(16, values(), REQUESTS[1]).await;
        let leases = case.watch(16);
        let all: Vec<&Lease> = leases.iter().collect();
        tokio::time::sleep(EVERY / 2).await;
        drops(&case, (1..=16, 8));
        live(&all, finding(&case, 2)).await;
        let client = &case.lab.client;
        assert_eq!(client.rpm_limit(&case.lab.at), Some(16), "{what}");
        cured(&case);
        end(client);
        assert_eq!(client.rpm_limit(&case.lab.at), None, "{what}");

        let from = Instant::now();
        case.lab.silent(|silent| silent.next = 1);
        live(&all, finding(&case, 1)).await;
        assert_eq!(case.budgets_lost(from), 1, "{what}");
        costs(&case, &all, (1, 0), what).await;
        drop(leases);
        case.lab.stop().await;
    }
}

/// The device was silent for an hour, so the tests of three splits are due at
/// once when it is back, and so is a point that never answered before: that
/// one waits for no more than one of them.
#[tokio::test(start_paused = true)]
async fn many_tests_due_at_once_do_not_hold_up_a_silent_point() {
    for requests in LONG {
        let mut case = Case::start(33, values(), requests).await;
        case.lab.rest();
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
async fn is_tested_an_hour_later(requests: Requests) {
    // How many of them the device answers for together an hour later, and
    // the requests of a poll then, and the tests lost.
    for (most, normal, lost) in [(None, 2, 0), (Some(8), 3, 1), (Some(4), 5, 3)] {
        let mut case = Case::start(32, values(), requests).await;
        case.lab.rest();
        let leases = case.watch(32);
        let all: Vec<&Lease> = leases.iter().collect();
        polled_once().await;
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
        let timed = case.lab.timed(from).len();
        assert_eq!((case.lab.sent(RP, from), timed), (1, 1), "{what}");
        assert_eq!(case.lab.client.rpm_limit(&case.lab.at), None, "{what}");
        costs(&case, &all, (normal, 0), &what).await;
        drop(leases);
        case.lab.stop().await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_split_is_tested_an_hour_later() {
    is_tested_an_hour_later(LONG[0]).await;
}

#[tokio::test(start_paused = true)]
async fn a_split_is_tested_an_hour_later_with_the_clients_defaults() {
    is_tested_an_hour_later(LONG[1]).await;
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
        let point = vec![(case.lab.object(ai(40)), PointOptions::default())];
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

/// A device that refuses ReadPropertyMultiple once a split is known is read
/// by a request for each point's value, which needs no splits: each point is
/// live, nothing goes unanswered, and no test asks for several an hour later
/// either.
#[tokio::test(start_paused = true)]
async fn a_device_that_refuses_the_service_after_a_split_is_read_without() {
    let mut case = Case::start(32, values(), LONG[0]).await;
    case.lab.rest();
    let leases = case.watch(32);
    let all: Vec<&Lease> = leases.iter().collect();
    tokio::time::sleep(EVERY / 2).await;
    drops(&case, (17..=32, 8));
    live(&all, finding(&case, 2)).await;
    costs(&case, &all, (3, 0), "split").await;

    case.lab.quirks.refuse_rpm.store(true, Ordering::Relaxed);
    live(&all, 2 * EVERY).await;
    let from = Instant::now();
    let oldest = live(&all, HOUR + 2 * EVERY).await;
    assert!(oldest <= EVERY + TICK, "{oldest:?}");
    assert_eq!(case.lab.lost(from), []);
    assert_eq!(case.lab.sent(RPM, from), 0);
    let polls = case.lab.sent(RP, from) / 32;
    assert!(polls.abs_diff(362) <= 1, "{polls} polls");
    drop(leases);
    case.lab.stop().await;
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
        polled_once().await;
        let tries = usize::from(requests.1) + 1;
        drops(&case, (17..=32, 8));
        live(&all, finding(&case, 2)).await;
        costs(&case, &all, (3, 0), "the first").await;

        // Its one request is dropped beside those of the other hub: the first
        // time it asks for the time of restart too, and that teaches nothing.
        let from = Instant::now();
        let other = Hub::new(case.lab.client.clone(), values()).unwrap();
        let points = (17..=32).map(|n| (case.lab.object(ai(n)), PointOptions::default()));
        let more = other.watch_all(points.collect()).unwrap();
        tokio::time::sleep(2 * TICK).await;
        let both: Vec<&Lease> = leases.iter().chain(&more).collect();
        live(&both, 2 * finding(&case, 2)).await;
        assert_eq!(case.lab.lost(from).len(), 3 * tries, "{requests:?}");
        assert_eq!(case.lab.client.rpm_limit(&case.lab.at), None);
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
