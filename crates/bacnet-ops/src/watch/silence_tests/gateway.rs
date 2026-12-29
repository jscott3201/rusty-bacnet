//! A device that needs longer for some requests than for others, as a
//! gateway does that names itself at once and asks its field devices for
//! their points: a quick answer says nothing of how often the others have to
//! be asked for.

use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::time::Instant;

use super::super::hub::{Lease, WatchOptions};
use super::super::test_lab::{Place, RP, RPM, ai};
use super::{Case, EVERY, Requests, TICK, is_live, is_unreachable, polling, unanswered, wait};

const MINUTE: Duration = Duration::from_secs(60);

/// The timings under which its late answers are taken at all.
const RETRIED: [Requests; 3] = [
    (1, 3, Place::Local),
    (6, 3, Place::Local),
    (6, 3, Place::Routed),
];

/// Its points answer after one and a half timeouts, and the question which
/// instance it is at once.
fn gateway(case: &Case) {
    let mut late = case.lab.quirks.late.lock().unwrap();
    late.all = case.one * 3 / 2;
    late.question = Some(Duration::ZERO);
}

/// The object of `dead` answers no more: from now on it alone is found
/// silent, and the others are read again within a poll that is lost, each
/// point asked alone, and the next.
async fn only_it_is_silent(case: &Case, leases: &[Lease], dead: usize) {
    let from = Instant::now();
    let read = |lease: &Lease| is_live(lease) && lease.snapshot().updated >= Some(from);
    let points = u32::try_from(leases.len()).unwrap();
    let within = 2 * EVERY + 2 * case.budget + case.one * (2 * points + 6);
    let mut left = true;
    while left {
        left = false;
        for (at, lease) in leases.iter().enumerate().filter(|(at, _)| *at != dead) {
            assert!(!unanswered(lease), "AI {}: {:?}", at + 1, lease.snapshot());
            left |= !read(lease);
        }
        assert!(from.elapsed() <= within, "not within {within:?}");
        tokio::time::sleep(TICK).await;
    }
    wait(within, "the silent one", || unanswered(&leases[dead])).await;
}

/// The device was silent, and is found again by the question it answers at
/// once; and one of its objects is silent for good since then. That one is
/// taken for a silent object, and no other.
#[tokio::test(start_paused = true)]
async fn a_device_found_by_a_quick_answer_keeps_its_healthy_points() {
    for requests in RETRIED {
        for silent_after in [1, 2] {
            let options = WatchOptions {
                silent_after,
                ..polling()
            };
            let case = Case::start(8, options, requests).await;
            gateway(&case);
            let leases = case.watch(8);
            wait(5 * MINUTE, "started", || leases.iter().all(is_live)).await;
            tokio::time::sleep(3 * EVERY).await;
            case.lab.quirks.muted.store(true, Ordering::Relaxed);
            wait(3 * MINUTE, "silent", || leases.iter().all(is_unreachable)).await;
            // Its points come after it, so none of them is what is found.
            case.lab
                .silent(|silent| silent.objects = (1..=8).map(ai).collect());
            case.lab.quirks.muted.store(false, Ordering::Relaxed);
            let from = Instant::now();
            let polled = || case.lab.sent(RPM, from) > 0;
            wait(15 * MINUTE, "found", polled).await;
            case.lab.silent(|silent| silent.objects = vec![ai(3)]);
            only_it_is_silent(&case, &leases, 2).await;
            drop(leases);
            case.lab.stop().await;
        }
    }
}

/// The question is left out of the polls, and asked alone an hour later: its
/// quick answer comes between two polls, and one of the objects is silent
/// from then on.
#[tokio::test(start_paused = true)]
async fn a_quick_answer_between_two_polls_keeps_the_healthy_points() {
    for requests in RETRIED {
        let case = Case::start(8, polling(), requests).await;
        gateway(&case);
        case.lab.silent(|silent| silent.wildcard = true);
        case.lab.strange().await;
        let leases = case.watch(8);
        // Their first reads are lost with the question, and nothing says then
        // that the device needs two attempts: a probe that has them does.
        wait(10 * MINUTE, "started", || leases.iter().all(is_live)).await;
        tokio::time::sleep(3 * EVERY).await;
        case.lab.silent(|silent| silent.wildcard = false);
        let from = Instant::now();
        let asked = || case.lab.sent(RP, from) > 0;
        wait(65 * MINUTE, "asked alone", asked).await;
        case.lab.silent(|silent| silent.objects = vec![ai(3)]);
        only_it_is_silent(&case, &leases, 2).await;
        drop(leases);
        case.lab.stop().await;
    }
}
