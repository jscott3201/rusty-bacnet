//! A request a device always drops costs the polls no request budget once it
//! is known, for hours, wherever in a poll it goes (#3188): as the first one
//! too, though nothing sent after it says anything of its size, and beside
//! another that is dropped.

use std::ops::RangeInclusive;

use super::super::hub::Lease;
use super::super::test_lab::{RP, RPM, ai, lab_at};
use super::*;

/// The points watched: a poll takes three requests for 16 each.
const POINTS: u32 = 48;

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
/// it, and it goes by ReadProperty.
fn never(input: u32) -> Fault {
    Fault {
        dropped: vec![(input..=input, 0)],
        misses: 10,
        normal: (6, 2),
        limit: None,
        tests: 5,
    }
}

/// The answered requests of each poll since `from`, of both services.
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
    let (rpm, rp) = (answered(RPM), answered(RP));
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

/// The polls since `from`, each with a request budget lost: all attempts of
/// one request.
fn budgets_lost(case: &Case, from: Instant) -> usize {
    let lost = case.lab.lost(from);
    let tries = (case.budget.as_nanos() / case.one.as_nanos()) as usize;
    let runs = lost.chunk_by(|a, b| b.at - a.at == case.one && a.objects == b.objects);
    runs.filter(|run| run.len() == tries).count()
}

/// With the client's defaults and the default interval, for two and a half
/// hours: the polls that lose a budget before the hub knows, and none after;
/// each poll whole, with the same requests; and no value older than a poll
/// interval and the timeout that a test may take of the next poll.
async fn costs_nothing_once_known(fault: Fault) {
    let mut case = Case::start(POINTS, values(), REQUESTS[2]).await;
    case.lab.rest();
    let leases = case.watch(POINTS);
    let all: Vec<&Lease> = leases.iter().collect();
    tokio::time::sleep(EVERY / 2).await;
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
    assert_eq!(budgets_lost(&case, from), fault.misses);
    assert_eq!(case.lab.client.rpm_limit(&lab_at()), fault.limit);

    let known = Instant::now();
    let oldest = live(&all, Duration::from_secs(9000)).await;
    assert!(oldest <= EVERY + case.one + TICK, "{oldest:?}");
    assert_eq!(budgets_lost(&case, known), 0);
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
    assert_eq!(case.lab.client.rpm_limit(&lab_at()), None);
    drop(leases);
    case.lab.stop().await;
}

#[tokio::test(start_paused = true)]
async fn the_first_request_goes_in_two() {
    costs_nothing_once_known(eight(1..=16)).await;
}

#[tokio::test(start_paused = true)]
async fn one_in_the_middle_goes_in_two() {
    costs_nothing_once_known(eight(17..=32)).await;
}

#[tokio::test(start_paused = true)]
async fn the_last_request_goes_in_two() {
    costs_nothing_once_known(eight(33..=48)).await;
}

#[tokio::test(start_paused = true)]
async fn a_point_of_the_first_request_goes_by_itself() {
    costs_nothing_once_known(never(1)).await;
}

#[tokio::test(start_paused = true)]
async fn a_point_of_one_in_the_middle_goes_by_itself() {
    costs_nothing_once_known(never(24)).await;
}

#[tokio::test(start_paused = true)]
async fn a_point_of_the_last_request_goes_by_itself() {
    costs_nothing_once_known(never(48)).await;
}

/// The one between them is answered each time before the other is lost.
#[tokio::test(start_paused = true)]
async fn the_first_and_the_last_request_go_in_two() {
    costs_nothing_once_known(Fault {
        dropped: vec![(1..=16, 8), (33..=48, 8)],
        misses: 4,
        normal: (5, 0),
        limit: None,
        tests: 2,
    })
    .await;
}

/// Two in a row with none answered between them: that looks as if the size
/// were why, and the limit stands as long as either is dropped.
#[tokio::test(start_paused = true)]
async fn two_requests_in_a_row_make_a_limit() {
    costs_nothing_once_known(Fault {
        dropped: vec![(1..=16, 8), (17..=32, 8)],
        misses: 2,
        normal: (6, 0),
        limit: Some(16),
        tests: 1,
    })
    .await;
}
