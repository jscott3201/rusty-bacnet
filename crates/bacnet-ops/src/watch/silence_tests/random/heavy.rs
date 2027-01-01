//! Points a device never answers together at random, among enough others for
//! several requests a poll: some of them, or two such sets, as many at once
//! as it still answers, polled and checked, all checks in the same polls or
//! in groups, one or two of them at fault, with more faults at first, and
//! points that come and go. Every point stays live; no request is left
//! unanswered for a third time within the hour, and none any more once it is
//! known what goes together. That is tried again an hour later, after the
//! polls, and costs none of them a request then either. And an hour after
//! the device answers all, a poll takes no more requests than ever.

use std::collections::BTreeMap;

use super::super::super::PointOptions;
use super::super::super::test_lab::{RP, RPM};
use super::*;

/// The seeds of these runs, beside the one that found a fault.
const SEEDS: Range<u64> = 0..2;

/// That of the first 300 that found the test of a request size to leave out
/// the points only checked: too few were polled for one as large.
const FOUND: [Run; 1] = [(288, 0)];

/// Watch `leases` for `run`: each is live all the while, and, while it is
/// polled, its value is no older than `most`.
async fn live(leases: &[Lease], run: Duration, most: Duration, what: &str) {
    let mut polled = vec![Instant::now(); leases.len()];
    let until = Instant::now() + run;
    while Instant::now() < until {
        for (lease, polled) in leases.iter().zip(&mut polled) {
            let snapshot = lease.snapshot();
            assert_eq!(snapshot.state, Phase::Live, "{what}: {snapshot:?}");
            if snapshot.source == Some(Source::Cov) {
                *polled = Instant::now();
            } else {
                let age = snapshot.updated.unwrap().max(*polled).elapsed();
                assert!(age <= most, "{what}: {age:?} old: {snapshot:?}");
            }
        }
        tokio::time::sleep(4 * TICK).await;
    }
}

/// How often each request for several points was lost since `from`, by the
/// objects it named; its retries go an APDU timeout apart.
fn lost_together(case: &Case, from: Instant) -> BTreeMap<Vec<u32>, usize> {
    let mut times: BTreeMap<Vec<u32>, usize> = BTreeMap::new();
    let mut before: Option<(Vec<u32>, Instant)> = None;
    for lost in case
        .lab
        .lost(from)
        .iter()
        .filter(|lost| lost.service == RPM)
    {
        let mut inputs: Vec<u32> = lost.objects.iter().map(|o| o.instance_number()).collect();
        inputs.sort_unstable();
        let retry = before
            .as_ref()
            .is_some_and(|(of, at)| *of == inputs && lost.at - *at == case.one);
        if !retry && inputs.len() > 1 {
            *times.entry(inputs.clone()).or_default() += 1;
        }
        before = Some((inputs, lost.at));
    }
    times
}

async fn run((seed, _): Run) {
    // Not the runs the same seeds make elsewhere.
    let mut rng = Rng::new(seed, 0x5B11_7000_0000);
    let (timeout, retries, _) = REQUESTS[rng.below(LOCAL)];
    let requests = (timeout, retries, place(seed, FOUND.contains(&(seed, 0))));
    let inputs = 17 + rng.below(32);
    let every = EVERY * [1, 1, 3][rng.below(3)];
    let subscribed = [0, 0, 1 + rng.below(12)][rng.below(3)];
    let options = WatchOptions {
        subscribe: subscribed > 0,
        max_subscriptions: (subscribed > 0).then_some(subscribed),
        poll_every: every,
        check_every: (subscribed > 0).then_some(every * [1, 3][rng.below(2)]),
        ..values()
    };
    let points = u32::try_from(inputs).unwrap();
    // One more for a point that comes.
    let mut case = Case::start(points + 1, options, requests).await;
    case.lab.rest();
    let tries = usize::from(requests.1) + 1;
    // The subscribed ones at once, or in up to three groups, each checked in
    // another poll.
    let mut spread = Rng::new(seed, 0x6409_7500);
    let groups = match !FOUND.contains(&(seed, 0)) && spread.chance(50) {
        true => (2 + spread.below(2)).min(subscribed.max(1)),
        false => 1,
    };
    let mut leases = Vec::new();
    for group in 0..groups {
        let inputs = 1 + group * subscribed / groups..=(group + 1) * subscribed / groups;
        let point = |n| (case.lab.object(ai(n as u32)), PointOptions::default());
        leases.extend(case.lab.hub.watch_all(inputs.map(point).collect()).unwrap());
        if groups > 1 {
            tokio::time::sleep(every - TICK).await;
        }
    }
    let polled = subscribed as u32 + 1..=points;
    let polled = polled.map(|n| (case.lab.object(ai(n)), PointOptions::default()));
    leases.extend(case.lab.hub.watch_all(polled.collect()).unwrap());
    let what = format!(
        "heavy seed {seed}: {requests:?}, {subscribed} of {inputs} subscribed in {groups}, \
         checks {:?}, every {every:?}",
        case.lab.hub.inner.options.check_every
    );
    let asked = || case.lab.sent(RPM, Instant::now() - every * 6 + TICK);
    tokio::time::sleep(MINUTE + every).await;

    // Half of them are of the first request, after which a poll sends no other.
    let first = !FOUND.contains(&(seed, 0)) && Rng::new(seed, 0xF125_7000).chance(50);
    let sets: Vec<(Vec<u32>, usize)> = (0..1 + rng.below(2))
        .map(|_| {
            // Beside each other, or anywhere.
            let count = 1 + rng.below(6);
            let from = 1 + rng.below(inputs - count) as u32;
            let near = rng.chance(50);
            let one = |at: usize, rng: &mut Rng| match near {
                true => from + at as u32,
                false => 1 + rng.below(inputs) as u32,
            };
            let mut heavy: Vec<u32> = (0..count).map(|at| one(at, &mut rng)).collect();
            if first {
                // The polled points come first.
                let first = (inputs - subscribed).min(16) as u32;
                let within = |input: &u32| subscribed as u32 + 1 + (input - 1) % first;
                heavy = heavy.iter().map(within).collect();
            }
            heavy.sort_unstable();
            heavy.dedup();
            let most = rng.below(heavy.len());
            (heavy, most)
        })
        .collect();
    // Of those in groups, half are such a set with each of two groups.
    let sets = match groups > 1 && spread.chance(50) {
        true => {
            let first = spread.below(inputs - subscribed - 1) as u32;
            let polled = [first, first + 1].map(|at| subscribed as u32 + 1 + at);
            let checked = |group| 1 + (group * subscribed / groups) as u32;
            let set = |group| ([&polled[..], &[checked(group)]].concat(), 2);
            vec![set(0), set(groups - 1)]
        }
        false => sets,
    };
    let start = |case: &Case| {
        for (heavy, most) in &sets {
            Fault::Together(heavy.clone(), *most).start(case);
        }
    };
    let what = format!("{what}: {sets:?}");
    start(&case);
    // More at first, for some runs.
    let more = rng.chance(50);
    if more {
        let fault = Fault::draw(&mut rng, points, tries);
        println!("{what}, at first {fault:?}");
        fault.start(&case);
        tokio::time::sleep(MINUTE * (1 + rng.below(10) as u32)).await;
        let manner = Manner {
            name: Name::Answered,
            late: Duration::ZERO,
            above: None,
            question: false,
        };
        manner.set(&case);
        start(&case);
        case.lab.announce(LAB);
        let healed = Instant::now();
        let within = manner.back_within(points, every, &case) + case.budget * 8;
        while !leases.iter().all(super::super::is_live) {
            assert!(healed.elapsed() <= within, "{what}: {within:?}");
            tokio::time::sleep(TICK).await;
        }
    } else {
        println!("{what}");
    }

    // Each point whose request is lost is asked alone after it, some of them
    // in vain at first.
    let most = every + case.budget + (2 * inputs as u32 + 4) * case.one;
    let from = Instant::now();
    live(&leases, 10 * MINUTE, most, &what).await;
    if rng.chance(50) {
        let gone = leases.remove(rng.below(leases.len()));
        println!("{} goes", gone.point().object);
    }
    if rng.chance(30) {
        let point = vec![(case.lab.object(ai(points + 1)), PointOptions::default())];
        leases.extend(case.lab.hub.watch_all(point).unwrap());
        println!("one comes");
        tokio::time::sleep(every + case.budget).await;
    }
    live(&leases, 35 * MINUTE, most, &what).await;
    for (inputs, times) in lost_together(&case, from) {
        assert!(times <= 2, "{what}: {inputs:?} lost {times} times");
    }
    let known = Instant::now();
    live(&leases, 5 * MINUTE, every + TICK, &what).await;
    assert_eq!(case.lab.lost(known), [], "{what}: known by now");

    // What the other faults at first left behind ends within the hour, and a
    // point that went ends what was known of others. The requests then ask
    // for points together that weren't before.
    if more || leases.len() != inputs {
        live(&leases, 35 * MINUTE, most, &what).await;
        println!("lost since: {:?}", lost_together(&case, known));
    }

    // Each split and limit is tested meanwhile, and still stands: the polls
    // lose nothing for it, and one is at most as late as the last attempt of
    // a test that began in time.
    let late = if tries > 1 { case.one } else { Duration::ZERO };
    let tested = Instant::now();
    live(&leases, 70 * MINUTE, every + late + TICK, &what).await;
    for (inputs, times) in lost_together(&case, tested) {
        assert!(times <= 2, "{what}: {inputs:?} lost {times} times later");
    }

    // Within an hour each split and limit is tested, one a poll.
    case.lab.silent(|silent| silent.together.clear());
    let cured = Instant::now();
    live(&leases, 60 * MINUTE + 8 * every, every + TICK, &what).await;
    assert_eq!(case.lab.lost(cured), [], "{what}");
    assert_eq!(case.lab.client.rpm_limit(&case.lab.at), None, "{what}");
    let polls = case.polls(Instant::now() - every * 6 + TICK).len();
    let full = polls * leases.len().div_ceil(16);
    let sent = asked();
    let normal = if subscribed == 0 {
        sent == full
    } else {
        sent <= full
    };
    assert!(normal, "{what}: {sent} requests in {polls} polls");
    assert_eq!(case.lab.sent(RP, cured + 60 * MINUTE + 8 * every), 0);
    drop(leases);
    settle().await;
    case.lab.stop().await;
}

/// Each third run from the one of number `third`, to share the time.
fn are_found(third: usize) {
    passes(runs(&FOUND, SEEDS, 0).skip(third).step_by(3), run);
}

#[test]
fn points_a_device_never_answers_together_are_found() {
    are_found(0);
}

#[test]
fn points_a_device_never_answers_together_are_found_2() {
    are_found(1);
}

#[test]
fn points_a_device_never_answers_together_are_found_3() {
    are_found(2);
}
