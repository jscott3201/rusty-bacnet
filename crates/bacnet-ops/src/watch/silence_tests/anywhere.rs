//! A request a device always drops costs the polls no request budget once it
//! is known, for hours, wherever in a poll it goes (#3188): as the first one
//! too, though nothing sent after it says anything of its size, and beside
//! another that is dropped.

use std::ops::RangeInclusive;

use super::super::PointOptions;
use super::super::hub::Lease;
use super::super::test_cases::by_case;
use super::super::test_lab::{RP, RPM, ai};
use super::*;

/// The points watched: a poll takes three requests for 16 each.
const POINTS: u32 = 48;

/// The client's defaults, on its own network and behind a router.
const PLACED: [Requests; 2] = [REQUESTS[2], REQUESTS[4]];

/// Objects the device answers for together only so many at a time.
type Dropped = (RangeInclusive<u32>, usize);

/// What the device drops, and what comes of it.
struct Fault {
    dropped: Vec<Dropped>,
    /// The polls that lose a request until the hub knows.
    misses: usize,
    /// What each poll sends then, by ReadPropertyMultiple and ReadProperty.
    normal: (usize, usize),
    /// The largest request then, if the address has a limit.
    limit: Option<usize>,
    /// The tests of what is known that go unanswered in each hour.
    tests: usize,
}

/// No more than eight of these are answered together: they go in two.
fn eight(dropped: RangeInclusive<u32>) -> Fault {
    Fault {
        dropped: vec![(dropped, 8)],
        misses: 2,
        normal: (4, 0),
        limit: None,
        tests: 1,
    }
}

/// This one is never answered by ReadPropertyMultiple: five splits lead to
/// it, one after two misses and each other after one, and it goes by
/// ReadProperty.
fn never(input: u32) -> Fault {
    Fault {
        dropped: vec![(input..=input, 0)],
        misses: 6,
        normal: (6, 2),
        limit: None,
        tests: 5,
    }
}

/// The answered requests of each poll since `from`, of both services, but for
/// the hourly one of the device's time of restart.
fn each_poll(case: &Case, from: Instant) -> Vec<(usize, usize)> {
    let answered = |service| {
        let mut sent = case.lab.sent_at(service);
        for lost in case.lab.lost(from) {
            let own = sent.iter().position(|at| *at == lost.at);
            own.filter(|_| lost.service == service)
                .map(|at| sent.remove(at));
        }
        sent.retain(|at| *at >= from);
        sent
    };
    let (rpm, mut rp) = (answered(RPM), answered(RP));
    for timed in case.lab.timed(from) {
        let own = rp.iter().position(|at| *at == timed);
        rp.remove(own.expect("it is answered"));
    }
    let polls = bursts(rpm.iter().copied());
    let ends = polls.iter().skip(1).copied().chain([Instant::now()]);
    let within = |sent: &[Instant], (from, to): (Instant, Instant)| {
        sent.iter().filter(|at| (from..to).contains(at)).count()
    };
    let polls = polls.iter().copied().zip(ends);
    polls
        .map(|at| (within(&rpm, at), within(&rp, at)))
        .collect()
}

/// With the client's defaults and the default interval, for two and a half
/// hours: the polls that lose a budget before the hub knows, and none after;
/// each poll whole, with the same requests; and no value older than a poll
/// interval and the timeout that a test may take of the next poll.
async fn costs_nothing_once_known(fault: Fault, requests: Requests) {
    let mut case = Case::start(POINTS, values(), requests).await;
    case.lab.rest();
    let leases = case.watch(POINTS);
    let all: Vec<&Lease> = leases.iter().collect();
    polled_once().await;
    let dropped = fault.dropped.iter().cloned();
    let dropped: Vec<_> = dropped
        .map(|(inputs, most)| (inputs.map(ai).collect(), most))
        .collect();
    case.lab.silent(|silent| silent.together = dropped);
    let from = Instant::now();
    // One asked alone after a loss may go unanswered too, once.
    let late = EVERY + case.budget + case.one;
    let oldest = live(&all, late * (fault.misses as u32 + 1)).await;
    assert!(oldest <= late + TICK, "{oldest:?}");
    assert_eq!(case.budgets_lost(from), fault.misses);
    assert_eq!(case.lab.client.rpm_limit(&case.lab.at), fault.limit);

    let known = Instant::now();
    let oldest = live(&all, Duration::from_secs(9000)).await;
    assert!(oldest <= EVERY + case.one + TICK, "{oldest:?}");
    assert_eq!(case.budgets_lost(known), 0);
    let polls = each_poll(&case, known);
    assert!(polls.len() >= 890, "{} polls", polls.len());
    let others: Vec<_> = polls.iter().filter(|poll| **poll != fault.normal).collect();
    assert!(others.is_empty(), "{others:?}");
    // Two attempts end one timeout after the next poll is due.
    let lost = case.lab.lost(known);
    assert_eq!(lost.len(), 2 * 2 * fault.tests, "{lost:?}");

    // An hour after the device is cured, all is as it was.
    case.lab.silent(|silent| silent.together.clear());
    live(&all, Duration::from_secs(3600) + 8 * EVERY).await;
    let from = Instant::now();
    live(&all, 6 * EVERY).await;
    let polls = each_poll(&case, from);
    assert!(polls.iter().all(|poll| *poll == (3, 0)), "{polls:?}");
    assert_eq!(case.lab.client.rpm_limit(&case.lab.at), None);
    drop(leases);
    case.lab.stop().await;
}

async fn the_first_request_goes_in_two(requests: Requests) {
    costs_nothing_once_known(eight(1..=16), requests).await;
}

by_case!(the_first_request_goes_in_two in PLACED: defaults, defaults_routed);

async fn one_in_the_middle_goes_in_two(requests: Requests) {
    costs_nothing_once_known(eight(17..=32), requests).await;
}

by_case!(one_in_the_middle_goes_in_two in PLACED: defaults, defaults_routed);

async fn the_last_request_goes_in_two(requests: Requests) {
    costs_nothing_once_known(eight(33..=48), requests).await;
}

by_case!(the_last_request_goes_in_two in PLACED: defaults, defaults_routed);

async fn a_point_of_the_first_request_goes_by_itself(requests: Requests) {
    costs_nothing_once_known(never(1), requests).await;
}

by_case!(a_point_of_the_first_request_goes_by_itself in PLACED: defaults, defaults_routed);

async fn a_point_of_one_in_the_middle_goes_by_itself(requests: Requests) {
    costs_nothing_once_known(never(24), requests).await;
}

by_case!(a_point_of_one_in_the_middle_goes_by_itself in PLACED: defaults, defaults_routed);

async fn a_point_of_the_last_request_goes_by_itself(requests: Requests) {
    costs_nothing_once_known(never(48), requests).await;
}

by_case!(a_point_of_the_last_request_goes_by_itself in PLACED: defaults, defaults_routed);

/// What is known of a point at fault stands as others come and go. Another
/// is added, and an hour later one goes that was asked for with it: neither
/// starts the search again, and no poll loses a budget for more than an
/// hour after each.
async fn a_point_at_fault_stays_known_as_others_come_and_go(requests: Requests) {
    let mut case = Case::start(POINTS + 1, values(), requests).await;
    case.lab.rest();
    let mut leases = case.watch(POINTS);
    tokio::time::sleep(EVERY / 2).await;
    case.lab
        .silent(|silent| silent.together = vec![(vec![ai(24)], 0)]);
    let from = Instant::now();
    let late = EVERY + case.budget + case.one;
    live(&leases.iter().collect::<Vec<_>>(), late * 7).await;
    assert_eq!(case.budgets_lost(from), 6);

    let known = Instant::now();
    let long = Duration::from_secs(4000);
    leases.push(case.lab.hub.watch(case.lab.object(ai(POINTS + 1))).unwrap());
    tokio::time::sleep(TICK).await;
    let oldest = live(&leases.iter().collect::<Vec<_>>(), long).await;
    assert!(oldest <= EVERY + case.one + TICK, "{oldest:?}");
    // It shared the first request that was split, and the first half.
    let gone = leases.remove(17);
    assert_eq!(gone.point().object, ai(18));
    drop(gone);
    let oldest = live(&leases.iter().collect::<Vec<_>>(), long).await;
    assert!(oldest <= EVERY + case.one + TICK, "{oldest:?}");
    assert_eq!(case.budgets_lost(known), 0);
    assert_eq!(case.lab.client.rpm_limit(&case.lab.at), None);
    drop(leases);
    case.lab.stop().await;
}

by_case!(a_point_at_fault_stays_known_as_others_come_and_go in PLACED: defaults, defaults_routed);

/// The one between them is answered each time before the other is lost.
async fn the_first_and_the_last_request_go_in_two(requests: Requests) {
    let fault = Fault {
        dropped: vec![(1..=16, 8), (33..=48, 8)],
        misses: 4,
        normal: (5, 0),
        limit: None,
        tests: 2,
    };
    costs_nothing_once_known(fault, requests).await;
}

by_case!(the_first_and_the_last_request_go_in_two in PLACED: defaults, defaults_routed);

/// Two in a row with none answered between them: that looks as if the size
/// were why, and the limit stands as long as either is dropped.
async fn two_requests_in_a_row_make_a_limit(requests: Requests) {
    let fault = Fault {
        dropped: vec![(1..=16, 8), (17..=32, 8)],
        misses: 2,
        normal: (6, 0),
        limit: Some(16),
        tests: 1,
    };
    costs_nothing_once_known(fault, requests).await;
}

by_case!(two_requests_in_a_row_make_a_limit in PLACED: defaults, defaults_routed);

/// The test of a limit asks for the points whose misses made it: a larger
/// request for others is answered, and would have the limit go, though the
/// device drops theirs as before. So it stands, and no poll loses a request
/// for it, hour after hour.
async fn a_healthy_request_ends_no_limit(requests: Requests) {
    let mut case = Case::start(40, values(), requests).await;
    case.lab.rest();
    let points = |inputs: RangeInclusive<u32>| {
        let points = inputs.map(|n| (case.lab.object(ai(n)), PointOptions::default()));
        case.lab.hub.watch_all(points.collect()).unwrap()
    };
    // The only ones at first, so that nothing as large is answered.
    let mut leases = points(1..=8);
    polled_once().await;
    let dropped = (1..=8).map(ai).collect();
    case.lab
        .silent(|silent| silent.together = vec![(dropped, 4)]);
    let from = Instant::now();
    tokio::time::sleep(4 * (EVERY + case.budget)).await;
    assert_eq!(case.budgets_lost(from), 2);
    assert_eq!(case.lab.client.rpm_limit(&case.lab.at), Some(8));

    // Four requests' worth, of twice the size that was dropped.
    leases.extend(points(9..=40));
    tokio::time::sleep(2 * EVERY).await;
    let all: Vec<&Lease> = leases.iter().collect();
    let known = Instant::now();
    let oldest = live(&all, Duration::from_secs(9000)).await;
    assert!(oldest <= EVERY + case.one + TICK, "{oldest:?}");
    assert_eq!(case.budgets_lost(known), 0);
    // Two tests, of two attempts each.
    assert_eq!(case.lab.lost(known).len(), 4);
    assert_eq!(case.lab.client.rpm_limit(&case.lab.at), Some(8));
    drop(leases);
    case.lab.stop().await;
}

by_case!(a_healthy_request_ends_no_limit in PLACED: defaults, defaults_routed);
